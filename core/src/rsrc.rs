//! The RSRC container behind `.vi`, `.ctl`, `.llb` and `.lvlibp` files.

use crate::util::*;

pub struct Section<'a> {
    pub index: i32,
    pub data: &'a [u8],
}
pub struct Rsrc<'a> {
    /// `LVIN` for a VI, `LVCC` for a control, `LVAR` for a library of VIs.
    pub kind: [u8; 4],
    blocks: Vec<([u8; 4], Vec<Section<'a>>)>,
}

impl<'a> Rsrc<'a> {
    pub fn parse(d: &'a [u8]) -> Result<Self, &'static str> {
        if d.len() < 32 {
            return Err(if d.is_empty() { "file is empty" } else { "file is too short" });
        }
        if &d[..4] != b"RSRC" {
            return Err("not a LabVIEW resource file");
        }
        const BAD: &str = "file is cut short or damaged";
        let mut kind = [0; 4];
        kind.copy_from_slice(&d[8..12]);
        let info = be32(d, 16).ok_or(BAD)? as usize;
        let data = be32(d, 24).ok_or(BAD)? as usize;
        let rel = be32(d, info.checked_add(44).ok_or(BAD)?).ok_or(BAD)? as usize;
        let list = info.checked_add(rel).ok_or(BAD)?;
        let n = (be32(d, list).ok_or(BAD)? as usize).wrapping_add(1);
        if n > 4096 {
            return Err(BAD);
        }
        let mut blocks = Vec::with_capacity(n);
        for i in 0..n {
            let o = list + 4 + i * 12;
            let id = d.get(o..o + 4).ok_or(BAD)?;
            let cnt = (be32(d, o + 4).ok_or(BAD)? as usize).wrapping_add(1);
            let off = list.checked_add(be32(d, o + 8).ok_or(BAD)? as usize).ok_or(BAD)?;
            if cnt > d.len() / 20 + 1 {
                return Err(BAD);
            }
            let mut secs = Vec::with_capacity(cnt);
            for k in 0..cnt {
                let e = off.checked_add(k * 20).ok_or(BAD)?;
                let index = be32(d, e).ok_or(BAD)? as i32;
                let at = data.checked_add(be32(d, e + 12).ok_or(BAD)? as usize).ok_or(BAD)?;
                // One bad section should not hide the others.
                let Some(len) = be32(d, at) else { continue };
                let Some(s) = (at + 4).checked_add(len as usize).and_then(|z| d.get(at + 4..z)) else { continue };
                secs.push(Section { index, data: s });
            }
            blocks.push(([id[0], id[1], id[2], id[3]], secs));
        }
        Ok(Rsrc { kind, blocks })
    }
    pub fn sections(&self, id: &[u8; 4]) -> &[Section<'a>] {
        self.blocks.iter().find(|b| &b.0 == id).map_or(&[], |b| &b.1)
    }
    pub fn first(&self, id: &[u8; 4]) -> Option<&'a [u8]> {
        self.sections(id).first().map(|s| s.data)
    }
    pub fn has(&self, id: &[u8; 4]) -> bool {
        self.blocks.iter().any(|b| &b.0 == id)
    }
    /// Files packed inside an `.llb`, as `(name, bytes)`.
    pub fn members(&self) -> Vec<(String, &'a [u8])> {
        let mut out = Vec::new();
        let Some(dir) = self.first(b"ADir") else { return out };
        let body = self.sections(b"UCRF");
        // Header, then: id, type, version, 20 bytes of flags and times, name, pad to 4.
        let count = be32(dir, 20).unwrap_or(0) as usize;
        let mut p = 24;
        for _ in 0..=count.min(dir.len() / 33) {
            let Some(id) = be32(dir, p) else { break };
            let Some((name, q)) = pstr(dir, p + 32) else { break };
            if let Some(s) = body.iter().find(|s| s.index == id as i32) {
                out.push((text(name), s.data));
            }
            p = (q + 3) & !3;
        }
        out
    }
}
