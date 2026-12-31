//! Windows DLL and EXE headers: bitness, .NET, and which other DLLs they import.

use crate::model::*;
use crate::path::LvPath;
use crate::util::*;

pub fn read(rec: &mut FileRec, d: &[u8]) {
    if parse(rec, d).is_none() {
        rec.error = Some("not a readable Windows binary".into());
        rec.complete = false;
    }
}

fn parse(rec: &mut FileRec, d: &[u8]) -> Option<()> {
    if d.get(..2)? != b"MZ" {
        return None;
    }
    let pe = le32(d, 0x3c)? as usize;
    if d.get(pe..pe.checked_add(4)?)? != b"PE\0\0" {
        return None;
    }
    let machine = le16(d, pe + 4)?;
    let nsec = le16(d, pe + 6)? as usize;
    let optsz = le16(d, pe + 20)? as usize;
    let opt = pe + 24;
    let plus = le16(d, opt)? == 0x20b;
    let dirs = opt + if plus { 112 } else { 96 };
    let dir = |i: usize| le32(d, dirs + i * 8).unwrap_or(0) as usize;
    let secs: Vec<(usize, usize, usize)> = (0..nsec.min(96))
        .filter_map(|i| {
            let s = opt + optsz + i * 40;
            Some((le32(d, s + 12)? as usize, le32(d, s + 8)?.max(le32(d, s + 16)?) as usize, le32(d, s + 20)? as usize))
        })
        .collect();
    let at =
        |rva: usize| secs.iter().find(|s| rva >= s.0 && rva - s.0 < s.1).and_then(|s| (rva - s.0).checked_add(s.2));
    let net = dir(14) != 0;
    if net {
        rec.flags |= flag::DOTNET;
    }
    // .NET "Any CPU" files carry the x86 machine code but run in both.
    let any_cpu =
        net && at(dir(14)).and_then(|c| le32(d, c + 16)).is_some_and(|f| f & 1 == 1 && f & 2 == 0) && machine == 0x14c;
    match machine {
        0x14c if !any_cpu => rec.flags |= flag::X86,
        0x8664 => rec.flags |= flag::X64,
        _ => {}
    }
    for (index, step, name_at) in [(1, 20, 12), (13, 32, 4)] {
        let rva = dir(index);
        if rva == 0 {
            continue;
        }
        let Some(mut p) = at(rva) else { continue };
        for _ in 0..512 {
            let Some(n) = le32(d, p + name_at).filter(|&n| n != 0) else { break };
            if let Some(s) = at(n as usize).and_then(|o| d.get(o..)) {
                let e = s.iter().take(260).position(|&c| c == 0).unwrap_or(0);
                if e > 0 {
                    let name = text(&s[..e]);
                    rec.links.push(Link { role: Role::Dll, name: vec![], path: Some(LvPath::Abs(name)), inner: false });
                }
            }
            p += step;
        }
    }
    Some(())
}
