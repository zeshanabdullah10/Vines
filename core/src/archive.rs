//! Reads `.zip` (and `.vip`, which is a zip) and `.tar` archives held in memory.

use crate::util::*;

/// No single LabVIEW source file comes close to this. Stops decompression bombs.
const MAX_FILE: usize = 256 << 20;

pub fn is_zip(d: &[u8]) -> bool {
    d.starts_with(b"PK\x03\x04") || d.starts_with(b"PK\x05\x06")
}

/// Calls `f(path, bytes)` for each file that `want` accepts.
pub fn unzip(d: &[u8], want: impl Fn(&str) -> bool, mut f: impl FnMut(&str, &[u8])) -> Result<usize, String> {
    let lo = d.len().saturating_sub(66_000);
    let end = (lo..d.len().saturating_sub(21))
        .rev()
        .find(|&i| &d[i..i + 4] == b"PK\x05\x06")
        .ok_or("the zip file is cut short or damaged")?;
    let bad = "the zip file is damaged";
    let n = le16(d, end + 10).ok_or(bad)? as usize;
    let mut p = le32(d, end + 16).ok_or(bad)? as usize;
    if n == 0xffff || p == 0xffff_ffff {
        return Err("zip64 archives are not supported; unzip it and use the folder".into());
    }
    let mut count = 0;
    for _ in 0..n {
        if d.get(p..p + 4) != Some(b"PK\x01\x02") {
            return Err(bad.into());
        }
        let flags = le16(d, p + 8).ok_or(bad)?;
        let method = le16(d, p + 10).ok_or(bad)?;
        let csize = le32(d, p + 20).ok_or(bad)? as usize;
        let usize_ = le32(d, p + 24).ok_or(bad)? as usize;
        let nl = le16(d, p + 28).ok_or(bad)? as usize;
        let skip = le16(d, p + 30).ok_or(bad)? as usize + le16(d, p + 32).ok_or(bad)? as usize;
        let lh = le32(d, p + 42).ok_or(bad)? as usize;
        let name = text(d.get(p + 46..p + 46 + nl).ok_or(bad)?).replace('\\', "/");
        p += 46 + nl + skip;
        if name.ends_with('/') || !want(&name) {
            continue;
        }
        if flags & 1 != 0 {
            return Err("the zip file is password protected".into());
        }
        let body = lh
            .checked_add(30 + le16(d, lh + 26).ok_or(bad)? as usize + le16(d, lh + 28).ok_or(bad)? as usize)
            .ok_or(bad)?;
        let raw = body.checked_add(csize).and_then(|e| d.get(body..e)).ok_or(bad)?;
        match method {
            0 => f(&name, raw),
            8 => {
                let cap = usize_.saturating_add(64).min(MAX_FILE);
                match miniz_oxide::inflate::decompress_to_vec_with_limit(raw, cap) {
                    Ok(v) => f(&name, &v),
                    Err(_) => f(&name, &[]),
                }
            }
            _ => f(&name, &[]),
        }
        count += 1;
    }
    Ok(count)
}

/// Enough of tar for `git archive` output, including long names in pax headers.
pub fn untar(d: &[u8], want: impl Fn(&str) -> bool, mut f: impl FnMut(&str, &[u8])) {
    let cstr = |s: &[u8]| text(&s[..s.iter().position(|&b| b == 0).unwrap_or(s.len())]);
    let mut p = 0;
    let mut long: Option<String> = None;
    while let Some(h) = d.get(p..p + 512) {
        if h[0] == 0 {
            break;
        }
        let size = h[124..136]
            .iter()
            .filter(|b| (b'0'..=b'7').contains(b))
            .fold(0usize, |a, &b| a.saturating_mul(8).saturating_add((b - b'0') as usize));
        let Some(body) = (p + 512).checked_add(size).and_then(|e| d.get(p + 512..e)) else { break };
        match h[156] {
            b'x' => {
                let t = text(body);
                long = t.lines().find_map(|l| l.split_once(" path=").map(|x| x.1.to_string())).or(long);
            }
            b'L' => long = Some(cstr(body)),
            b'0' | 0 => {
                let mut n = cstr(&h[..100]);
                let pre = cstr(&h[345..500]);
                if !pre.is_empty() {
                    n = format!("{pre}/{n}");
                }
                let n = long.take().unwrap_or(n);
                if want(&n) {
                    f(&n, body);
                }
            }
            _ => {}
        }
        p += 512 + size.div_ceil(512) * 512;
    }
}
