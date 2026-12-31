//! Turns the bytes of one file into one or more [`FileRec`]s.

use crate::model::*;
use crate::path::LvPath;
use crate::rsrc::Rsrc;
use crate::util::*;
use crate::{libfile, links, pe};

/// Files worth opening. Everything else is only noted by name.
pub fn wanted(path: &str) -> bool {
    // Libraries unpacked to folders keep members such as `semaphor.llb/Semaphore RefNum`.
    if !file_name(path).contains('.') && dir_name(path).to_ascii_lowercase().ends_with(".llb") {
        return true;
    }
    matches!(
        ext(path).as_str(),
        "vi" | "ctl"
            | "vim"
            | "vit"
            | "ctt"
            | "llb"
            | "lvlib"
            | "lvclass"
            | "lvproj"
            | "lvlibp"
            | "xctl"
            | "xnode"
            | "dll"
            | "ocx"
            | "exe"
            | "seq"
    )
}

pub fn scan(path: &str, d: &[u8]) -> Vec<FileRec> {
    let e = ext(path);
    if e == "llb" {
        // An `.llb` behaves like a folder, so its members get paths inside it.
        return match Rsrc::parse(d) {
            Ok(r) => r
                .members()
                .into_iter()
                // Menus and other extras may be packed next to the VIs.
                .filter(|(n, b)| wanted(n) && ext(n) != "llb" || !n.contains('.') || is_vi(b))
                .flat_map(|(n, b)| scan(&format!("{path}/{n}"), b))
                .collect(),
            Err(m) => {
                let mut r = FileRec::new(path.to_string(), d.len());
                r.error = Some(m.into());
                r.complete = false;
                vec![r]
            }
        };
    }
    let mut r = FileRec::new(path.to_string(), d.len());
    if r.kind == Kind::Other {
        return vec![vi(path.to_string(), d)];
    }
    r.hash = hash(d);
    match r.kind {
        Kind::Dll | Kind::Exe => pe::read(&mut r, d),
        Kind::Packed if d.starts_with(b"MZ") => packed(&mut r, d),
        Kind::Library | Kind::Class | Kind::Project | Kind::XControl | Kind::XNode => libfile::read(&mut r, d),
        Kind::Sequence => sequence(&mut r, d),
        _ => return vec![vi(path.to_string(), d)],
    }
    dedupe(&mut r.links);
    vec![r]
}

/// On Windows a packed library is a DLL-shaped file with LabVIEW's own archive as a resource.
fn packed(r: &mut FileRec, d: &[u8]) {
    match find(d, b"LEIF", 0) {
        // Tag, size, build stamp, LabVIEW version.
        Some(o) => r.version = be32(d, o + 14).and_then(Version::from_raw),
        None => {
            r.error = Some("not a readable packed library".into());
            r.complete = false;
        }
    }
}

fn is_vi(d: &[u8]) -> bool {
    matches!(d.get(8..12), Some(b"LVIN" | b"LVCC"))
}

fn vi(path: String, d: &[u8]) -> FileRec {
    let mut r = FileRec::new(path, d.len());
    if r.kind == Kind::Other {
        // Members of old libraries may have no extension, e.g. `Semaphore RefNum`.
        r.kind = if d.get(8..12) == Some(b"LVCC") { Kind::Ctl } else { Kind::Vi };
    }
    r.hash = hash(d);
    let f = match Rsrc::parse(d) {
        Ok(f) => f,
        Err(m) => {
            r.error = Some(m.into());
            r.complete = false;
            return r;
        }
    };
    if let Some(v) = f.first(b"vers") {
        r.version = be32(v, 0).and_then(Version::from_raw);
        r.saved_by = v.get(6..).and_then(|x| pstr(x, 0)).map(|x| text(x.0)).filter(|s| !s.is_empty());
    }
    if let Some(s) = f.first(b"LVSR") {
        r.version = be32(s, 0).and_then(Version::from_raw).or(r.version);
        let e = be32(s, 4).unwrap_or(0);
        let g = be32(s, 8).unwrap_or(0);
        let bit = |v: u32, b: u32| v >> b & 1 == 1;
        let mut set = |on: bool, x: u32| {
            if on {
                r.flags |= x
            }
        };
        set(e & 0b1111 != 0 || bit(e, 16), flag::BROKEN);
        set(bit(e, 5), flag::REENTRANT);
        set(bit(e, 7), flag::SHARED_CLONES);
        set(bit(e, 11), flag::DYNAMIC);
        set(bit(e, 12), flag::BREAKPOINT);
        set(bit(e, 14), flag::RUN_ON_OPEN);
        set(bit(e, 17), flag::SUBROUTINE);
        set(bit(g, 10), flag::SOURCE_ONLY);
        set(bit(g, 11) || bit(g, 17), flag::INLINE);
        set(bit(g, 19), flag::POLYMORPHIC);
    }
    const MD5_EMPTY: [u8; 16] = [0xd4, 0x1d, 0x8c, 0xd9, 0x8f, 0, 0xb2, 4, 0xe9, 0x80, 9, 0x98, 0xec, 0xf8, 0x42, 0x7e];
    if f.first(b"BDPW").and_then(|b| b.get(..16)).is_some_and(|h| h != MD5_EMPTY) {
        r.flags |= flag::PASSWORD;
    }
    let diagram = [b"BDHb", b"BDHc", b"BDHP", b"BDHX"].iter().any(|b| f.has(b));
    if r.kind != Kind::Ctl && !diagram {
        r.flags |= flag::NO_DIAGRAM;
    }
    if let Some(b) = f.first(b"LIBN") {
        let mut p = 4;
        for _ in 0..be32(b, 0).unwrap_or(0).min(16) {
            let Some((s, q)) = pstr(b, p) else { break };
            r.owner.push(text(s));
            p = q;
        }
    }
    if let Some(i) = f.first(b"icl8").and_then(|b| b.get(..1024)) {
        let mut a = Box::new([0u8; 1024]);
        a.copy_from_slice(i);
        r.icon = Some(a);
    }
    tables(&f, &mut r);
    let own = r.links.len();
    inner_tables(&f, &mut r, 0);
    r.links[own..].iter_mut().for_each(|l| l.inner = true);
    r.links.retain(|l| !embedded(l));
    dedupe(&mut r.links);
    r
}

fn tables(f: &Rsrc, r: &mut FileRec) {
    for t in [b"LIvi", b"LIbd", b"LIfp", b"LIds"] {
        for s in f.sections(t) {
            r.complete &= links::read_table(s.data, &mut r.links);
        }
    }
}
/// Tables of the VIs stored inside a VI. LabVIEW keeps a private copy of each malleable or
/// Express VI in its caller. The copy's own table names the real source.
fn inner_tables(f: &Rsrc, r: &mut FileRec, depth: u32) {
    if depth < 8 {
        for s in f.sections(b"VINS") {
            let start = find(&s.data[..s.data.len().min(256)], b"RSRC\r\n", 0);
            if let Some(g) = start.and_then(|o| Rsrc::parse(&s.data[o..]).ok()) {
                tables(&g, r);
                inner_tables(&g, r, depth + 1);
            }
        }
    }
}

/// True for a link to one of those private copies. They are called
/// `442a73b9-8abb-42ef-a319-57e943e9f4ee.vi` or `Instance 2 17Saved Lissajous .vi`.
fn embedded(l: &Link) -> bool {
    let Some(n) = l.path.as_ref().map(LvPath::name).or(l.name.last().map(String::as_str)) else { return false };
    let guid = |s: &str| {
        s.len() == 36
            && s.bytes().enumerate().all(|(i, c)| match i {
                8 | 13 | 18 | 23 => c == b'-',
                _ => c.is_ascii_hexdigit(),
            })
    };
    let own = |n: &str| {
        n.strip_suffix(".vi").is_some_and(guid)
            || n.strip_prefix("Instance").is_some_and(|r| r.starts_with([' ', ':']) && r.contains("Saved"))
    };
    own(n) || l.name.last().is_some_and(|n| own(n))
}

fn hash(d: &[u8]) -> u64 {
    use std::hash::Hasher;
    let mut h = Fx::default();
    h.write(d);
    h.finish()
}

fn dedupe(l: &mut Vec<Link>) {
    let mut seen = Set::default();
    l.retain(|x| seen.insert(x.clone()));
}

/// TestStand sequence files: binary, XML or INI.
fn sequence(r: &mut FileRec, d: &[u8]) {
    // Whatever it calls, it takes TestStand to run it.
    r.links.push(Link {
        role: Role::Resource,
        name: vec![],
        path: Some(LvPath::Sym("<teststand>/TestStand".into())),
        inner: false,
    });
    if d.starts_with(b"TOF1") {
        r.saved_by = d.get(114..164).map(|b| text(b.split(|&c| c == 0).next().unwrap_or(b))).filter(|s| !s.is_empty());
        if let Err(e) = binary_sequence(r, d) {
            r.error = Some(e.into());
            r.complete = false;
        }
    } else if d[..d.len().min(4096)].iter().filter(|&&b| b == 0).count() > 8 {
        r.error = Some("not a TestStand sequence file".into());
        r.complete = false;
    } else {
        text_sequence(r, d);
    }
}

/// Properties that hold the file a step calls. Descriptions and defaults use other names.
const STEP_PATHS: [&str; 7] = ["vipath", "libpath", "sfpath", "assemblypath", "projectpath", "classpath", "modelfile"];

/// Fixed header, `PMCZ`, unpacked size, then a zlib stream. Unpacked, that is a property
/// tree followed by its strings. A property names itself and its value by string number.
fn binary_sequence(r: &mut FileRec, d: &[u8]) -> Result<(), &'static str> {
    let bad = "damaged TestStand sequence file";
    let z = find(d, b"PMCZ", 0).filter(|&z| z < 4096).ok_or(bad)?;
    let size = le32(d, z + 4).ok_or(bad)? as usize;
    if size > 1 << 28 || size / 1100 > d.len() {
        return Err(bad);
    }
    let x = miniz_oxide::inflate::decompress_to_vec_zlib_with_limit(&d[z + 8..], size).map_err(|_| bad)?;
    if x.len() != size || x.last() != Some(&0) {
        return Err(bad);
    }
    // Walk the strings from the end until the number in front of them equals their count.
    let mut at = Vec::new();
    let mut end = x.len() - 1;
    let start = loop {
        let nul = x[..end].iter().rposition(|&b| b == 0).ok_or(bad)?;
        at.push((nul + 1, end));
        if nul >= 3 && le32(&x, nul - 3) == Some(at.len() as u32) {
            break nul + 1;
        }
        end = nul;
    };
    at.reverse();
    let s = |i: u32| at.get(i as usize).map(|&(a, b)| &x[a..b]);
    let named: Vec<bool> =
        at.iter().map(|&(a, b)| STEP_PATHS.iter().any(|n| x[a..b].eq_ignore_ascii_case(n.as_bytes()))).collect();
    for o in 12..start.saturating_sub(7) {
        let (Some(n), Some(v)) = (le32(&x, o), le32(&x, o + 4)) else { break };
        if !named.get(n as usize).copied().unwrap_or(false) {
            continue;
        }
        // Either a value typed in for this step, or one kept by the step type.
        let typed = x[o - 12..o - 4] == [2, 0, 0, 0, 0, 0, 0, 0];
        if typed || x[o - 4..o] == [11, 0, 0, 0] {
            if let Some(v) = s(v).filter(|v| v.len() < 1024) {
                step_path(r, &text(v));
            }
        }
    }
    Ok(())
}

/// The text formats are searched for anything that looks like a code module.
fn text_sequence(r: &mut FileRec, d: &[u8]) {
    let mut p = 0;
    while let Some(o) = find(d, b".", p) {
        p = o + 1;
        let rest = &d[o + 1..d.len().min(o + 9)];
        let n = rest.iter().take_while(|c| c.is_ascii_alphanumeric()).count();
        if step_role(&String::from_utf8_lossy(&rest[..n]).to_ascii_lowercase()).is_none() {
            continue;
        }
        let stop = |c: u8| matches!(c, b'"' | b'<' | b'>' | b'|' | b'*' | b'?' | b'=' | b';' | b',') || c < 32;
        let mut s = o;
        while s > 0 && o - s < 400 && !stop(d[s - 1]) {
            s -= 1;
        }
        step_path(r, &libfile::unescape(&text(&d[s..o + 1 + n])));
    }
}

fn step_role(ext: &str) -> Option<Role> {
    Some(match ext {
        "vi" | "vim" => Role::Launch,
        "lvproj" | "lvlibp" | "lvlib" | "lvclass" | "seq" => Role::Resource,
        "dll" | "exe" => Role::Dll,
        _ => return None,
    })
}

fn step_path(r: &mut FileRec, p: &str) {
    let t = p.replace("\\\\", "/").replace('\\', "/");
    // `My Computer/x.vi` is a place in a LabVIEW project, not on disk.
    let t = t.trim().trim_start_matches("My Computer/");
    let e = ext(t);
    let Some(role) = step_role(&e) else { return };
    if file_name(t).len() <= e.len() + 1 || t.contains("://") || t.contains('"') {
        return;
    }
    let path = if t.as_bytes().get(1) == Some(&b':') {
        LvPath::Abs(t.to_string())
    } else {
        let mut up = 1;
        let mut t = t.trim_start_matches("./");
        while let Some(x) = t.strip_prefix("../") {
            up += 1;
            t = x;
        }
        LvPath::Rel { up, rest: t.to_string() }
    };
    r.links.push(Link { role, name: vec![], path: Some(path), inner: false });
}
