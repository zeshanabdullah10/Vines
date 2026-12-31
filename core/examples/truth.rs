//! Compares Vines with LabVIEW's own dependency list, which every `.lvproj` stores.
//! Usage: truth <LabVIEW folder> <projects folder>
use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
};
use vines_core::{analyze::*, model::*, path::LvPath, scan};
struct Dir(PathBuf);
impl Install for Dir {
    fn read(&self, p: &str) -> Look {
        let Some((r, t)) = p.split_once('/') else { return Look::Unknown };
        let d = match r.to_lowercase().as_str() {
            "<vilib>" => "vi.lib",
            "<userlib>" => "user.lib",
            "<instrlib>" => "instr.lib",
            "<resource>" => "resource",
            _ => return Look::Unknown,
        };
        fs::read(self.0.join(d).join(t)).map_or(Look::Absent, Look::Found)
    }
}
fn walk(d: &Path, out: &mut Vec<PathBuf>) {
    for e in fs::read_dir(d).into_iter().flatten().flatten() {
        let p = e.path();
        if p.is_dir() {
            walk(&p, out)
        } else {
            out.push(p)
        }
    }
}
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let inst = Dir(a[1].clone().into());
    let mut all = vec![];
    walk(Path::new(&a[2]), &mut all);
    let (mut same, mut tot, mut hit, mut want_n, mut extra_n) = (0, 0, 0, 0, 0);
    for proj in all.iter().filter(|p| p.extension().is_some_and(|e| e == "lvproj")) {
        let root = proj.parent().unwrap();
        let mut fs_ = vec![];
        walk(root, &mut fs_);
        let recs: Vec<FileRec> = fs_
            .iter()
            .filter_map(|p| {
                let r = p.strip_prefix(root).ok()?.to_string_lossy().replace('\\', "/");
                if !scan::wanted(&r) {
                    return None;
                }
                Some(scan::scan(&r, &fs::read(p).ok()?))
            })
            .flatten()
            .collect();
        let me = proj.file_name().unwrap().to_string_lossy().to_string();
        let want: BTreeSet<String> = recs
            .iter()
            .find(|r| r.path == me)
            .and_then(|r| r.project.as_ref())
            .map(|p| {
                p.recorded
                    .iter()
                    .filter_map(|x| match x {
                        LvPath::Sym(s) => Some(s.to_lowercase()),
                        _ => None,
                    })
                    .collect()
            })
            .unwrap_or_default();
        let an = analyze(recs, Options { install: Some(&inst), ..Default::default() });
        let start: Vec<u32> = an.find(&me);
        // Everything the project lists, then everything those load.
        let mut from: Vec<u32> = an.edges.iter().filter(|e| start.contains(&e.from)).map(|e| e.to).collect();
        let libs: Vec<u32> = from.clone();
        from.extend(an.edges.iter().filter(|e| libs.contains(&e.from) && e.role == Role::Member).map(|e| e.to));
        let seen = an.load.reach(&from);
        let got: BTreeSet<String> = an
            .nodes
            .iter()
            .enumerate()
            .filter(|(i, n)| seen[*i] && n.kind == NodeKind::External)
            .map(|(_, n)| n.path.to_lowercase())
            .collect();
        // LabVIEW does not list classes' members or DLLs under Dependencies in the same way.
        let f = |s: &BTreeSet<String>| -> BTreeSet<String> {
            s.iter().filter(|p| !p.ends_with(".dll") && !p.ends_with(".rc")).cloned().collect()
        };
        let (w, g) = (f(&want), f(&got));
        let miss: Vec<_> = w.difference(&g).collect();
        let extra: Vec<_> = g.difference(&w).collect();
        tot += 1;
        same += (miss.is_empty() && extra.is_empty()) as i32;
        hit += w.intersection(&g).count();
        want_n += w.len();
        extra_n += extra.len();
        println!("{:50} LabVIEW {:3}  Vines {:3}  missed {}  extra {}", me, w.len(), g.len(), miss.len(), extra.len());
        for m in miss.iter().take(8) {
            println!("     missed {m}");
        }
        for m in extra.iter().take(8) {
            println!("     extra  {m}");
        }
    }
    println!("\n{same}/{tot} identical; found {hit}/{want_n} of LabVIEW's entries; {extra_n} extra");
}
