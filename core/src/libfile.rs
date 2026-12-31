//! XML files: `.lvproj`, `.lvlib`, `.lvclass`, `.xctl`, `.xnode`.

use crate::model::*;
use crate::path::LvPath;
use crate::util::*;

fn attr<'a>(tag: &'a str, key: &str) -> Option<&'a str> {
    let mut from = 0;
    while let Some(i) = tag[from..].find(key) {
        let a = from + i;
        let v = a + key.len();
        let before = tag.as_bytes().get(a.wrapping_sub(1)).copied();
        if before.is_some_and(|b| b.is_ascii_whitespace()) && tag[v..].starts_with('=') {
            let q = *tag.as_bytes().get(v + 1)?;
            if q == b'"' || q == b'\'' {
                let rest = &tag[v + 2..];
                return rest.find(q as char).map(|e| &rest[..e]);
            }
        }
        from = v;
    }
    None
}

pub fn unescape(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    let mut o = String::with_capacity(s.len());
    let mut r = s;
    while let Some(i) = r.find('&') {
        o.push_str(&r[..i]);
        r = &r[i..];
        let Some(e) = r.find(';').filter(|&e| e <= 10) else {
            o.push('&');
            r = &r[1..];
            continue;
        };
        let c = match &r[1..e] {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            x => x
                .strip_prefix("#x")
                .and_then(|h| u32::from_str_radix(h, 16).ok())
                .or_else(|| x.strip_prefix('#').and_then(|n| n.parse().ok()))
                .and_then(char::from_u32),
        };
        match c {
            Some(c) => {
                o.push(c);
                r = &r[e + 1..];
            }
            None => {
                o.push('&');
                r = &r[1..];
            }
        }
    }
    o.push_str(r);
    o
}

/// LabVIEW's printable form for binary properties: six bits per character from `!`.
fn unpack(s: &str) -> Vec<u8> {
    let v: Vec<u8> = s.bytes().filter(|b| (0x21..=0x60).contains(b)).map(|b| (b - 0x21) & 63).collect();
    let mut o = Vec::with_capacity(v.len() * 3 / 4);
    for c in v.chunks_exact(4) {
        o.extend([c[0] << 2 | c[1] >> 4, c[1] << 4 | c[2] >> 2, c[2] << 6 | c[3]]);
    }
    o
}

/// The class history ends with the parent's qualified name followed by a path.
fn parent_of(history: &[u8], own: &str) -> Option<Vec<String>> {
    let mut best = None;
    let mut from = 0;
    while let Some(o) = find(history, b".lvclass", from) {
        from = o + 8;
        // Walk back to a `u32 count` whose strings end exactly here.
        for back in 5..(o + 8).min(600) {
            let s = o + 8 - back;
            let Some(n) = be32(history, s).filter(|n| (1..=8).contains(n)) else { continue };
            let mut q = s + 4;
            let mut names = Vec::new();
            for _ in 0..n {
                match pstr(history, q) {
                    Some((t, r)) if r <= o + 8 && !t.is_empty() => {
                        names.push(text(t));
                        q = r;
                    }
                    _ => break,
                }
            }
            if names.len() == n as usize && q == o + 8 {
                let pad = (0..4).any(|k| history.get(q + k..q + k + 4) == Some(b"PTH0"));
                if pad {
                    best = Some(names);
                }
                break;
            }
        }
    }
    best.filter(|n| !n.last().is_some_and(|x| x.eq_ignore_ascii_case(own)))
}

pub fn read(rec: &mut FileRec, d: &[u8]) {
    let s = String::from_utf8_lossy(d);
    let s: &str = &s;
    let root = match rec.kind {
        Kind::Project => "<Project",
        Kind::Class => "<LVClass",
        _ => "<",
    };
    if !s.contains(root) || !s.contains('>') {
        rec.error = Some("not a readable LabVIEW XML file".into());
        rec.complete = false;
        return;
    }
    let own = rec.name().to_string();
    let mut info = ProjectInfo::default();
    // (in Dependencies, in a build spec)
    let mut stack: Vec<(bool, bool)> = Vec::new();
    let mut lib_path: Option<LvPath> = None;
    let mut item = String::new();
    let mut p = 0;
    while let Some(i) = s[p..].find('<') {
        let a = p + i;
        let Some(e) = s[a..].find('>') else {
            rec.complete = false;
            break;
        };
        // A `>` inside an attribute is legal XML; LabVIEW writes `&gt;`, so this is safe.
        let tag = &s[a + 1..a + e];
        p = a + e + 1;
        if tag.starts_with("/Item") {
            stack.pop();
        } else if let Some(t) = tag.strip_prefix("Item") {
            let name = unescape(attr(t, "Name").unwrap_or(""));
            let ty = attr(t, "Type").unwrap_or("");
            item.clone_from(&name);
            let url = attr(t, "URL").map(unescape);
            let (mut dep, mut build) = stack.last().copied().unwrap_or_default();
            if rec.kind == Kind::Project {
                if stack.is_empty() && ty != "Dependencies" {
                    info.targets.push((name.clone(), ty.to_string()));
                }
                if build && stack.last().is_some_and(|x| x.1) && !ty.is_empty() && url.is_none() {
                    info.builds.push((name.clone(), ty.to_string()));
                }
            }
            if let Some(u) = url.as_deref().and_then(LvPath::from_url) {
                // Private data lives inside the class file itself.
                if ty == "Class Private Data" || ty.starts_with("Friended") {
                } else if dep {
                    info.recorded.push(u);
                } else if !build {
                    let role = if ty == "Parent" { Role::Parent } else { Role::Member };
                    rec.links.push(Link { role, name: vec![name.clone()], path: Some(u), inner: false });
                }
            }
            dep |= ty == "Dependencies";
            build |= ty == "Build";
            if !t.ends_with('/') {
                stack.push((dep, build));
            }
        } else if let Some(t) = tag.strip_prefix("Property") {
            if t.ends_with('/') {
                continue;
            }
            let Some(z) = s[p..].find("</Property>") else {
                rec.complete = false;
                break;
            };
            let val = &s[p..p + z];
            match attr(t, "Name").unwrap_or("") {
                "NI.Lib.ContainingLib" => rec.owner = unescape(val).split(':').map(str::to_string).collect(),
                "NI.Lib.ContainingLibPath" => lib_path = LvPath::from_url(&unescape(val)),
                "NI.ClassItem.IsStaticMethod" if val == "false" => rec.overrides.push(item.clone()),
                "NI.LV.All.SourceOnly" if val == "true" => rec.flags |= flag::SOURCE_ONLY,
                "NI.LVClass.Geneology" if rec.kind == Kind::Class => {
                    if let Some((x, y)) = val.find("<Val>").zip(val.rfind("</Val>")).filter(|(x, y)| x < y) {
                        let raw = unpack(&unescape(&val[x + 5..y]));
                        if let Some(n) = parent_of(&raw, &own) {
                            rec.links.push(Link { role: Role::Parent, name: n, path: None, inner: false });
                        }
                    }
                }
                _ => {}
            }
            p += z + 11;
        } else if rec.version.is_none() {
            if let Some(v) = attr(tag, "LVVersion").and_then(|v| u32::from_str_radix(v, 16).ok()) {
                rec.version = Version::from_raw(v);
            }
        }
    }
    if rec.links.iter().any(|l| l.role == Role::Parent && l.path.is_some()) {
        rec.links.retain(|l| l.role != Role::Parent || l.path.is_some());
    }
    if !rec.owner.is_empty() || lib_path.is_some() {
        rec.links.push(Link { role: Role::Owner, name: rec.owner.clone(), path: lib_path, inner: false });
    }
    if rec.kind == Kind::Project {
        rec.project = Some(Box::new(info));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn entities() {
        assert_eq!(unescape("/&lt;vilib&gt;/A &amp; B.vi"), "/<vilib>/A & B.vi");
        assert_eq!(unescape("a & b &#65;&#x42; &bad;"), "a & b AB &bad;");
    }
    #[test]
    fn attributes_match_whole_names() {
        assert_eq!(attr(" LongName=\"x\" Name=\"y\"", "Name"), Some("y"));
        assert_eq!(attr(" Name='q'", "Name"), Some("q"));
        assert_eq!(attr(" Name=q", "Name"), None);
    }
}
