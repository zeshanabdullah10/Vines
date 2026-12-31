//! Link tables: the `LIvi`, `LIbd`, `LIfp` and `LIds` blocks inside a VI.
//!
//! Layout: `u16 1`, list tag, `u32 count`, then `count` records of `u16 2`, record tag,
//! a qualified name and one or more paths. The declared count lets us prove that a
//! table was read completely.

use crate::model::{Link, Role};
use crate::path::LvPath;
use crate::util::*;

enum Action {
    Use(Role),
    /// Real record, but not a dependency on another file.
    Skip,
}

fn action(tag: &[u8]) -> Option<Action> {
    use Action::*;
    Some(match tag {
        // Calls, static references, polymorphic and malleable instances.
        b"IUVI" | b"VIVI" | b"PUPV" | b"VIPV" | b"SVVI" | b"SCVI" | b"BSVR" | b"IUIV" | b"GUGV" | b"VIGV" | b"VIIV"
        | b"IVGV" | b"VIAV" | b"HVIR" | b"HpVI" | b"VTVN" | b"IUPR" | b"VIPR" | b"DSCB" | b"DSSV" | b"LVIN"
        | b"POLY" | b"LVPR" | b"FBIV" | b"GIVI" | b"GIAY" | b"XIPY" | b"XIMD" | b"XNVI" | b"VIMS" | b"MNMS"
        | b"MSIM" | b"CBMS" | b"HpEx" | b"IVOV" | b"AP2I" | b"C2vi" | b"C2VI" | b"CMem" | b"MUDF" => Use(Role::Call),
        b"VICC" | b"TDCC" | b"LVCC" | b"CCCC" | b".2TD" | b"C2Pr" => Use(Role::TypeDef),
        b"VIPI" | b"FPPI" | b"DDPI" | b"TCPI" | b"DyOM" | b"PNOM" | b"VRPI" | b"RVPI" | b"DRPI" | b"DOPI" | b"HOPI"
        | b"UDPI" | b"AP2A" | b"AP2C" | b"CLIB" => Use(Role::Class),
        b"HEIR" => Use(Role::Parent),
        b"VILB" => Use(Role::Owner),
        b"NEXF" | b"DSEF" | b"XFun" | b"XNEF" | b"NCIN" | b"DSCN" | b"LVSB" => Use(Role::Dll),
        b"DNVA" | b"DNDA" => Use(Role::Assembly),
        b"AXVT" | b"AXDT" | b"AXTL" => Use(Role::ActiveX),
        b"VIVr" | b"VIVl" | b"HpVr" | b"HpVL" | b"DSVr" | b"DSVl" => Use(Role::Variable),
        b"VIXN" | b"VIXC" | b"HXCI" | b"HXNI" | b"XNXI" | b"XCXI" | b"LVXC" | b"XNDI" | b"XINT" | b"LIBR" | b"GINT"
        | b"VIRC" | b"RCFL" | b"RFil" | b"VIFl" | b"VIFN" | b"VIXF" | b"HOXF" | b"XNFP" | b"XFil" | b"HpFl"
        | b"HpFN" | b"XVPR" | b"XHPR" | b"XPLO" => Use(Role::Resource),
        // Conditional-compile symbols, data-space self links, I/O items, script nodes.
        b"H2CC" | b"V2CC" | b"CCLO" | b"DSDS" | b"VIDS" | b"EiVr" | b"HpEr" | b"NSCR" | b"DSSC" | b"SFTB" | b"V2LD"
        | b"H2LD" | b"VICI" | b"HpCI" | b"CILO" | b"OBDR" | b"OVIR" | b"OXTR" => Skip,
        _ => return None,
    })
}

/// Adds the links of one table to `out`. Returns true when it was read completely.
pub fn read_table(d: &[u8], out: &mut Vec<Link>) -> bool {
    let Some(want) = be32(d, 6) else { return d.len() < 10 };
    if want == 0 {
        return true;
    }
    // Record starts. Path tags such as `PTH0` can look like a record tag shifted by one
    // byte, so anything ending in `PTH` is not a start.
    let mut starts: Vec<(usize, bool)> = Vec::new();
    let mut i = 10;
    while i + 6 <= d.len() {
        if d[i] == 0 && d[i + 1] == 2 {
            let t = &d[i + 2..i + 6];
            let looks = (t[0].is_ascii_uppercase() || t[0] == b'.')
                && t[1..].iter().all(|c| c.is_ascii_alphanumeric())
                && &t[1..] != b"PTH";
            if looks {
                starts.push((i, action(t).is_some()));
                i += 6;
                continue;
            }
        }
        i += 1;
    }
    if starts.len() as u32 != want {
        starts.retain(|s| s.1);
    }
    let complete = starts.len() as u32 == want;
    for (k, &(s, _)) in starts.iter().enumerate() {
        let end = starts.get(k + 1).map_or(d.len(), |n| n.0);
        if let Some(Action::Use(role)) = action(&d[s + 2..s + 6]) {
            if let Some(l) = record(d, s + 6, end, role) {
                out.push(l);
            }
        }
    }
    complete
}

fn record(d: &[u8], from: usize, end: usize, role: Role) -> Option<Link> {
    let mut p = (from + 3) & !3;
    let mut name = Vec::new();
    if let Some(n) = be32(d, p).filter(|&n| n <= 16) {
        let mut q = p + 4;
        for _ in 0..n {
            match pstr(d, q) {
                Some((s, r)) if r <= end => {
                    // A two-byte `07 00` name means "the class I belong to".
                    if s != [7, 0] {
                        name.push(text(s));
                    }
                    q = r;
                }
                _ => {
                    name.clear();
                    q = p;
                    break;
                }
            }
        }
        p = q;
    }
    let mut path = None;
    while let Some(o) = find(&d[..end], b"PTH", p.min(end)) {
        match LvPath::parse(&d[..end], o) {
            Some((Some(x), _)) => {
                path = Some(x);
                break;
            }
            Some((None, next)) if name.is_empty() => p = next,
            // The first path belongs to the target. Later ones describe its library.
            Some((None, _)) => break,
            None => p = o + 3,
        }
    }
    if name.is_empty() && path.is_none() {
        return None;
    }
    Some(Link { role, name, path, inner: false })
}
