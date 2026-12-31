//! Finds and reads files: project folders, zips, git revisions and LabVIEW itself.

use rayon::prelude::*;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};
use vines_core::analyze::{Install, Look};
use vines_core::model::FileRec;
use vines_core::rsrc::Rsrc;
use vines_core::{archive, scan};

const SKIP: [&str; 6] = [".git", ".svn", ".hg", "node_modules", "VIObjCache", "__MACOSX"];

/// Counters another thread can watch while files are read.
#[derive(Default)]
pub struct Progress {
    pub total: AtomicUsize,
    pub done: AtomicUsize,
    /// Files that OneDrive or similar has to download first.
    pub online: AtomicUsize,
    pub stop: AtomicBool,
}

#[cfg(windows)]
fn online_only(e: &fs::DirEntry) -> bool {
    use std::os::windows::fs::MetadataExt;
    // FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS or FILE_ATTRIBUTE_OFFLINE
    e.metadata().is_ok_and(|m| m.file_attributes() & 0x40_1000 != 0)
}
#[cfg(not(windows))]
fn online_only(_: &fs::DirEntry) -> bool {
    false
}

fn walk(dir: &Path, rel: &str, out: &mut Vec<(PathBuf, String)>, p: &Progress) {
    if p.stop.load(Relaxed) {
        return;
    }
    let Ok(rd) = fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        // Links are skipped so a loop cannot trap us.
        let Ok(t) = e.file_type() else { continue };
        let name = e.file_name().to_string_lossy().into_owned();
        let r = if rel.is_empty() { name.clone() } else { format!("{rel}/{name}") };
        if t.is_dir() {
            if !SKIP.contains(&name.as_str()) {
                walk(&e.path(), &r, out, p);
            }
        } else if t.is_file() && scan::wanted(&r) {
            if online_only(&e) {
                p.online.fetch_add(1, Relaxed);
            }
            out.push((e.path(), r));
            p.total.store(out.len(), Relaxed);
        }
    }
}

pub fn read_folder(root: &Path, watch: &Progress) -> Vec<FileRec> {
    let mut list = Vec::new();
    walk(root, "", &mut list, watch);
    list.par_iter()
        .take_any_while(|_| !watch.stop.load(Relaxed))
        .inspect(|_| {
            watch.done.fetch_add(1, Relaxed);
        })
        .flat_map_iter(|(p, r)| match fs::read(p) {
            Ok(d) => scan::scan(r, &d),
            Err(e) => {
                let mut f = FileRec::new(r.clone(), 0);
                f.error = Some(format!("cannot open: {e}"));
                f.complete = false;
                vec![f]
            }
        })
        .collect()
}

/// A folder, a `.zip` or `.vip`, or a single file.
pub fn read_any(p: &Path) -> Result<Vec<FileRec>, String> {
    read_watched(p, &Progress::default())
}
pub fn read_watched(p: &Path, watch: &Progress) -> Result<Vec<FileRec>, String> {
    if p.is_dir() {
        return Ok(read_folder(p, watch));
    }
    let d = fs::read(p).map_err(|e| format!("cannot open {}: {e}", p.display()))?;
    if archive::is_zip(&d) {
        let mut v = Vec::new();
        archive::unzip(&d, scan::wanted, |n, b| v.extend(scan::scan(n, b)))?;
        return Ok(strip_root(v));
    }
    let n = p.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    if !scan::wanted(&n) {
        return Err(format!("{} is not a folder, a zip or a LabVIEW file", p.display()));
    }
    Ok(scan::scan(&n, &d))
}

/// Zips from GitHub wrap everything in one folder. Drop it so paths match.
fn strip_root(mut v: Vec<FileRec>) -> Vec<FileRec> {
    let first = v.first().and_then(|f| f.path.split_once('/')).map(|x| format!("{}/", x.0));
    if let Some(r) = first.filter(|r| v.iter().all(|f| f.path.starts_with(r.as_str()))) {
        v.iter_mut().for_each(|f| f.path = f.path[r.len()..].to_string());
    }
    v
}

/// Files as they were at a git revision, without touching the working copy.
pub fn read_rev(dir: &Path, rev: &str) -> Result<Vec<FileRec>, String> {
    if rev.starts_with('-') {
        return Err(format!("`{rev}` is not a git revision"));
    }
    let o = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["archive", "--format=tar", rev])
        .output()
        .map_err(|e| format!("cannot run git: {e}"))?;
    if !o.status.success() {
        return Err(format!("git could not read `{rev}`: {}", String::from_utf8_lossy(&o.stderr).trim()));
    }
    let mut list: Vec<(String, Vec<u8>)> = Vec::new();
    archive::untar(&o.stdout, scan::wanted, |n, b| list.push((n.to_string(), b.to_vec())));
    Ok(list.par_iter().flat_map_iter(|(n, b)| scan::scan(n, b)).collect())
}

/// A LabVIEW installation plus the shared add-ons folder used since LabVIEW 2022 Q3.
pub struct LabView {
    pub dir: PathBuf,
    /// Folders that contain `vi.lib`, `instr.lib` and so on.
    bases: Vec<PathBuf>,
}

fn roots() -> Vec<PathBuf> {
    ["ProgramFiles", "ProgramFiles(x86)"].iter().filter_map(std::env::var_os).map(PathBuf::from).collect()
}

pub fn installs() -> Vec<(String, bool, PathBuf)> {
    let mut v = Vec::new();
    for r in roots() {
        let x86 = r.to_string_lossy().contains("(x86)");
        for e in fs::read_dir(r.join("National Instruments")).into_iter().flatten().flatten() {
            let n = e.file_name().to_string_lossy().into_owned();
            if let Some(y) = n.strip_prefix("LabVIEW ") {
                if e.path().join("LabVIEW.exe").exists() {
                    v.push((y.to_string(), x86, e.path()));
                }
            }
        }
    }
    v.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    v
}

impl LabView {
    /// `want` is a folder, a year such as `2024` or `2024-32`, or `auto`.
    pub fn open(want: &str, minimum: Option<String>) -> Result<LabView, String> {
        let p = PathBuf::from(want);
        let dir = if p.join("vi.lib").is_dir() {
            p
        } else if p.is_dir() {
            return Err(format!("{want} has no vi.lib, so it is not a LabVIEW folder"));
        } else {
            let all = installs();
            let (year, only32) = want.strip_suffix("-32").map_or((want, false), |y| (y, true));
            let ok = |i: &&(String, bool, PathBuf)| {
                (year == "auto" || i.0 == year) && (!only32 || i.1) && i.2.join("vi.lib").is_dir()
            };
            // Prefer the version the project needs over the newest one.
            let exact = minimum.and_then(|m| all.iter().filter(ok).find(|i| m.ends_with(&i.0)));
            exact.or_else(|| all.iter().find(ok)).map(|i| i.2.clone()).ok_or_else(|| {
                let have: Vec<String> =
                    all.iter().map(|i| format!("{}{}", i.0, if i.1 { "-32" } else { "" })).collect();
                format!(
                    "no LabVIEW `{want}` found. Installed: {}",
                    if have.is_empty() { "none".into() } else { have.join(", ") }
                )
            })?
        };
        let mut bases = vec![dir.clone()];
        for r in roots() {
            // LVAddons\<driver>\<version>\vi.lib
            for d in fs::read_dir(r.join("NI/LVAddons")).into_iter().flatten().flatten() {
                for v in fs::read_dir(d.path()).into_iter().flatten().flatten() {
                    if v.path().is_dir() {
                        bases.push(v.path());
                    }
                }
            }
        }
        Ok(LabView { dir, bases })
    }
}

impl Install for LabView {
    fn read(&self, path: &str) -> Look {
        let (root, rest) = path.split_once('/').unwrap_or((path, ""));
        let sub = match root.to_ascii_lowercase().as_str() {
            "<vilib>" => "vi.lib",
            "<userlib>" => "user.lib",
            "<instrlib>" => "instr.lib",
            "<resource>" => "resource",
            _ => return Look::Unknown,
        };
        for b in &self.bases {
            let base = b.join(sub);
            let full = base.join(rest);
            if let Ok(d) = fs::read(&full) {
                return Look::Found(d);
            }
            if full.is_dir() {
                return Look::Found(vec![]);
            }
            // Inside a packed library, or a class's own private data.
            let low = rest.to_ascii_lowercase();
            for (ext, packed) in [(".llb/", true), (".lvclass/", false), (".lvlibp/", false), (".xctl/", false)] {
                let Some(i) = low.find(ext) else { continue };
                let Ok(d) = fs::read(base.join(&rest[..i + ext.len() - 1])) else { continue };
                if !packed {
                    return Look::Found(vec![]);
                }
                let name = &rest[i + ext.len()..];
                if let Ok(r) = Rsrc::parse(&d) {
                    if let Some((_, b)) = r.members().into_iter().find(|m| m.0.eq_ignore_ascii_case(name)) {
                        return Look::Found(b.to_vec());
                    }
                }
            }
        }
        Look::Absent
    }
}
