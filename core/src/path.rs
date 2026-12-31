//! LabVIEW paths as stored inside files (`PTH0`, `PTH1`, `PTH2`) and in XML `URL`s.

use crate::util::*;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum LvPath {
    /// Relative to the file that holds it. `up` counts components to remove, the first
    /// of which is the file name itself, so `up == 1` means "same folder".
    Rel { up: u16, rest: String },
    /// Starts at a LabVIEW folder such as `<vilib>`. Kept with the brackets.
    Sym(String),
    /// A full path, or a bare name such as `kernel32.dll`.
    Abs(String),
}

impl LvPath {
    /// Reads a path at `o`. `Some((None, next))` is a valid but empty path.
    pub fn parse(d: &[u8], o: usize) -> Option<(Option<LvPath>, usize)> {
        let tag = d.get(o..o + 4)?;
        let len = be32(d, o + 4)? as usize;
        let body = o + 8;
        let end = body.checked_add(len)?;
        if end > d.len() {
            return None;
        }
        if len < 4 {
            return Some((None, end));
        }
        let wide = match tag {
            b"PTH0" => false,
            b"PTH1" | b"PTH2" => true,
            _ => return None,
        };
        let mut comps: Vec<String> = Vec::new();
        let mut p = body + 4;
        let relative;
        if wide {
            let t = &d[body..body + 4];
            relative = t == b"rel " || t == b"unc ";
            while p + 2 <= end {
                let n = be16(d, p)? as usize;
                let s = d.get(p + 2..p + 2 + n)?;
                comps.push(text(s));
                p += 2 + n;
            }
        } else {
            relative = be16(d, body)? == 1;
            let n = be16(d, body + 2)? as usize;
            for _ in 0..n {
                if p >= end {
                    break;
                }
                let (s, q) = pstr(d, p)?;
                comps.push(text(s));
                p = q;
            }
        }
        Some((Self::from_comps(relative, comps), end))
    }

    pub fn from_comps(relative: bool, comps: Vec<String>) -> Option<LvPath> {
        if comps.is_empty() {
            return None;
        }
        if comps[0].starts_with('<') && comps[0].ends_with('>') {
            return Some(LvPath::Sym(comps.join("/")));
        }
        let up = comps.iter().take_while(|c| c.is_empty()).count();
        if relative || up > 0 {
            return Some(LvPath::Rel { up: up as u16, rest: comps[up..].join("/") });
        }
        if comps.len() > 1 && comps[0].len() == 1 && comps[0].as_bytes()[0].is_ascii_alphabetic() {
            return Some(LvPath::Abs(format!("{}:/{}", comps[0].to_ascii_uppercase(), comps[1..].join("/"))));
        }
        Some(LvPath::Abs(comps.join("/")))
    }

    /// `URL` attribute of an `<Item>`, already XML-unescaped.
    pub fn from_url(u: &str) -> Option<LvPath> {
        if u.is_empty() {
            return None;
        }
        if let Some(r) = u.strip_prefix("/<") {
            return Some(LvPath::Sym(format!("<{r}")));
        }
        if let Some(r) = u.strip_prefix('/') {
            // `/C/dir/file` style absolute path.
            let c: Vec<String> = r.split('/').map(str::to_string).collect();
            return Self::from_comps(false, c);
        }
        let mut up = 0;
        let mut r = u;
        while let Some(x) = r.strip_prefix("../") {
            up += 1;
            r = x;
        }
        Some(LvPath::Rel { up, rest: r.to_string() })
    }

    pub fn name(&self) -> &str {
        match self {
            LvPath::Rel { rest, .. } => file_name(rest),
            LvPath::Sym(s) | LvPath::Abs(s) => file_name(s),
        }
    }
    pub fn show(&self) -> String {
        match self {
            LvPath::Rel { up, rest } => format!("{}{}", "../".repeat((*up as usize).saturating_sub(1)), rest),
            LvPath::Sym(s) | LvPath::Abs(s) => s.clone(),
        }
    }
}

/// Applies a relative path to the file that holds it. `Err` carries the path when it
/// climbs out of the scanned folder.
pub fn join(base: &str, up: u16, rest: &str) -> Result<String, String> {
    let mut b: Vec<&str> = base.split('/').filter(|s| !s.is_empty()).collect();
    let mut over = 0;
    for _ in 0..up {
        if b.pop().is_none() {
            over += 1;
        }
    }
    for c in rest.split('/') {
        match c {
            "" | "." => {}
            ".." => {
                if b.pop().is_none() {
                    over += 1;
                }
            }
            _ => b.push(c),
        }
    }
    let s = b.join("/");
    if over > 0 {
        Err(format!("{}{}", "../".repeat(over), s))
    } else {
        Ok(s)
    }
}
