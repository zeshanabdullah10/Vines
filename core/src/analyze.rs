//! Joins files into one graph, then answers questions about it.

use crate::model::*;
use crate::path::{join, LvPath};
use crate::pkg::{labview_dll, teststand_file, windows_dll, Package, Source, Table};
use crate::util::*;
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum NodeKind {
    /// A file in the scanned folder.
    File,
    /// Lives in a LabVIEW folder such as `<vilib>`.
    External,
    /// Should be in the project, but is not.
    Missing,
    /// Relative path that leaves the scanned folder.
    Outside,
    /// Named by a TestStand sequence and not found here. TestStand has folders of its own
    /// that it searches, so this is a question rather than an error.
    Searched,
    Dll,
    Assembly,
    ActiveX,
    Variable,
}
impl NodeKind {
    pub fn tag(self) -> &'static str {
        match self {
            NodeKind::File => "file",
            NodeKind::External => "external",
            NodeKind::Missing => "missing",
            NodeKind::Outside => "outside",
            NodeKind::Searched => "searched",
            NodeKind::Dll => "dll",
            NodeKind::Assembly => "assembly",
            NodeKind::ActiveX => "activex",
            NodeKind::Variable => "variable",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Node {
    pub kind: NodeKind,
    pub name: String,
    /// Where it is, or where it was expected.
    pub path: String,
    pub package: Option<u32>,
    /// Set when a LabVIEW installation was checked.
    pub installed: Option<bool>,
    /// A full path from someone's PC, useful for tracking down a missing file.
    pub last_seen: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Edge {
    pub from: u32,
    pub to: u32,
    pub role: Role,
    /// The stored path was wrong but one file with that name was found elsewhere.
    pub moved: bool,
}

/// Compressed adjacency lists: `ix[n]..ix[n+1]` indexes into `to`.
#[derive(Default)]
pub struct Adj {
    pub ix: Vec<u32>,
    pub to: Vec<u32>,
}
impl Adj {
    pub fn build(n: usize, e: impl Iterator<Item = (u32, u32)> + Clone) -> Adj {
        let mut ix = vec![0u32; n + 1];
        for (a, _) in e.clone() {
            ix[a as usize + 1] += 1;
        }
        for i in 0..n {
            ix[i + 1] += ix[i];
        }
        let mut at = ix.clone();
        let mut to = vec![0; ix[n] as usize];
        for (a, b) in e {
            to[at[a as usize] as usize] = b;
            at[a as usize] += 1;
        }
        Adj { ix, to }
    }
    #[inline]
    pub fn of(&self, n: u32) -> &[u32] {
        &self.to[self.ix[n as usize] as usize..self.ix[n as usize + 1] as usize]
    }
    /// Everything reachable from `from`, including the start nodes.
    pub fn reach(&self, from: &[u32]) -> Vec<bool> {
        let mut seen = vec![false; self.ix.len() - 1];
        let mut st: Vec<u32> = Vec::new();
        for &f in from {
            if !seen[f as usize] {
                seen[f as usize] = true;
                st.push(f);
            }
        }
        while let Some(x) = st.pop() {
            for &y in self.of(x) {
                if !seen[y as usize] {
                    seen[y as usize] = true;
                    st.push(y);
                }
            }
        }
        seen
    }
    pub fn path(&self, from: u32, to: u32) -> Option<Vec<u32>> {
        let mut prev = vec![u32::MAX; self.ix.len() - 1];
        let mut q = std::collections::VecDeque::from([from]);
        prev[from as usize] = from;
        while let Some(x) = q.pop_front() {
            if x == to {
                let mut p = vec![to];
                let mut c = to;
                while c != from {
                    c = prev[c as usize];
                    p.push(c);
                }
                p.reverse();
                return Some(p);
            }
            for &y in self.of(x) {
                if prev[y as usize] == u32::MAX {
                    prev[y as usize] = x;
                    q.push_back(y);
                }
            }
        }
        None
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity {
    Error,
    Warning,
    Info,
}
impl Severity {
    pub fn tag(self) -> &'static str {
        match self {
            Severity::Error => "error",
            Severity::Warning => "warning",
            Severity::Info => "info",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Finding {
    pub severity: Severity,
    pub code: &'static str,
    pub title: String,
    pub fix: &'static str,
    pub nodes: Vec<u32>,
}

#[derive(Clone, Debug)]
pub struct Need {
    pub package: u32,
    /// VIs used from this package.
    pub items: Vec<u32>,
    /// Project files that use it directly.
    pub users: Vec<u32>,
}

pub struct Analysis {
    pub files: Vec<FileRec>,
    /// `nodes[..files.len()]` are the files, in the same order.
    pub nodes: Vec<Node>,
    pub edges: Vec<Edge>,
    pub packages: Vec<Package>,
    pub needs: Vec<Need>,
    /// What opening a file makes LabVIEW load.
    pub load: Adj,
    pub users: Adj,
    pub findings: Vec<Finding>,
    /// Oldest LabVIEW that can open everything.
    pub minimum: Option<Version>,
    pub versions: Vec<(Version, u32)>,
    /// Groups of libraries that need each other.
    pub cycles: Vec<Vec<u32>>,
    pub entries: Vec<u32>,
    /// Files that would no longer load if this one were removed, itself included.
    pub weight: Vec<u32>,
    /// Nothing refers to these.
    pub unused: Vec<u32>,
    /// Transitive nodes added while checking a LabVIEW installation.
    pub installed_scan: bool,
}

/// Reads files from a LabVIEW installation by symbolic path.
pub trait Install: Sync {
    fn read(&self, path: &str) -> Look;
}
pub enum Look {
    Found(Vec<u8>),
    Absent,
    /// A folder this installation cannot answer for.
    Unknown,
}

#[derive(Default)]
pub struct Options<'a> {
    pub table: Option<Table>,
    pub install: Option<&'a dyn Install>,
    /// Tells whether a path exists, starting from the scanned folder. Used for files outside
    /// it, such as `../x/y.vi`, and for kinds of file that are not read, such as icons.
    pub exists: Option<&'a dyn Fn(&str) -> bool>,
}

enum Hit {
    File(u32, bool),
    External(String),
    Missing(String),
    Searched(String),
    Outside(String),
    Dll(String),
    Ignore,
}

struct Index<'a> {
    path: Map<String, u32>,
    name: Map<String, Vec<u32>>,
    /// `<vilib>` and friends, when the scanned folder is itself a LabVIEW folder.
    roots: Vec<(&'static str, &'static str)>,
    exists: Option<&'a dyn Fn(&str) -> bool>,
}

impl<'a> Index<'a> {
    fn new(files: &[FileRec], exists: Option<&'a dyn Fn(&str) -> bool>) -> Index<'a> {
        let mut path = Map::default();
        let mut name: Map<String, Vec<u32>> = Map::default();
        path.reserve(files.len());
        for (i, f) in files.iter().enumerate() {
            let low = f.path.to_lowercase();
            name.entry(file_name(&low).to_string()).or_default().push(i as u32);
            path.insert(low, i as u32);
        }
        let mut roots = Vec::new();
        for (sym, dir) in
            [("<vilib>", "vi.lib"), ("<userlib>", "user.lib"), ("<instrlib>", "instr.lib"), ("<resource>", "resource")]
        {
            let p = format!("{dir}/");
            if files
                .iter()
                .any(|f| f.path.len() > p.len() && f.path.as_bytes()[..p.len()].eq_ignore_ascii_case(p.as_bytes()))
            {
                roots.push((sym, dir));
            }
        }
        Index { path, name, roots, exists }
    }
    fn at(&self, p: &str) -> Option<u32> {
        let low = p.to_lowercase();
        if let Some(&i) = self.path.get(&low) {
            return Some(i);
        }
        // `Actor.lvclass/Actor.ctl`: private data is stored inside the class file.
        let d = dir_name(&low);
        if d.ends_with(".lvclass") || d.ends_with(".xctl") || d.ends_with(".lvlibp") {
            return self.path.get(d).copied();
        }
        // Members of a packed library: `x.lvlibp/folder/y.vi`.
        low.find(".lvlibp/").and_then(|i| self.path.get(&low[..i + 7]).copied())
    }
    /// Same file name somewhere else. LabVIEW searches in the same way.
    fn elsewhere(&self, files: &[FileRec], l: &Link, name: &str) -> Option<u32> {
        let c = self.name.get(&name.to_lowercase())?;
        let own = &l.name[..l.name.len().saturating_sub(1)];
        let mut best = c.iter().copied().filter(|&i| {
            let o = &files[i as usize].owner;
            l.name.is_empty() || (o.len() == own.len() && o.iter().zip(own).all(|(a, b)| a.eq_ignore_ascii_case(b)))
        });
        let first = best.next()?;
        best.next().is_none().then_some(first)
    }
    fn resolve(&self, files: &[FileRec], base: &str, l: &Link) -> Hit {
        let name = l.path.as_ref().map(LvPath::name).or(l.name.last().map(String::as_str)).unwrap_or("");
        let moved = |e: Hit| self.elsewhere(files, l, name).map_or(e, |i| Hit::File(i, true));
        match &l.path {
            Some(LvPath::Sym(s)) => {
                let (root, rest) = s.split_once('/').unwrap_or((s, ""));
                if let Some((_, dir)) = self.roots.iter().find(|r| r.0.eq_ignore_ascii_case(root)) {
                    let p = format!("{dir}/{rest}");
                    if let Some(i) = self.at(&p) {
                        return Hit::File(i, false);
                    }
                    // Menus and pictures of a folder that is part of this scan.
                    if !crate::scan::wanted(&p) && self.exists.is_none_or(|f| f(&p)) {
                        return Hit::Ignore;
                    }
                }
                Hit::External(s.clone())
            }
            Some(LvPath::Rel { up, rest }) => {
                // A path with nothing to climb and no extension is an internal marker.
                if rest.is_empty() || (*up == 0 && !rest.contains(['.', '/'])) {
                    return if name.eq_ignore_ascii_case("LabVIEW") || l.role == Role::Dll {
                        Hit::Ignore
                    } else {
                        moved(Hit::Ignore)
                    };
                }
                // Without `..` the path starts beside the file, as in XML `URL`s.
                let up = if *up == 0 { 1 } else { *up };
                let there = join(base, up, rest);
                // A copy inside a copy counts its path from one level deeper each time.
                if l.inner && up > 1 && !there.as_ref().is_ok_and(|p| self.at(p).is_some()) {
                    if let Some(i) = (1..up.min(5)).find_map(|k| self.at(&join(base, up - k, rest).ok()?)) {
                        return Hit::File(i, false);
                    }
                }
                match there {
                    Ok(p) if p.starts_with('<') => Hit::External(p),
                    Ok(p) => match self.at(&p) {
                        Some(i) => Hit::File(i, false),
                        None if l.role == Role::Dll && !rest.contains('/') && is_known_dll(rest) => {
                            Hit::Dll(rest.clone())
                        }
                        // Folders, icons, INI files: only the disk knows about these.
                        None if !crate::scan::wanted(&p) && self.exists.is_none_or(|f| f(&p)) => Hit::Ignore,
                        None => moved(Hit::Missing(p)),
                    },
                    Err(p) => moved(Hit::Outside(p)),
                }
            }
            Some(LvPath::Abs(s)) => {
                if s.eq_ignore_ascii_case("LabVIEW") {
                    return Hit::Ignore;
                }
                if !s.contains('/') {
                    if let Some(i) = self.name.get(&s.to_lowercase()).and_then(|v| v.first()) {
                        return Hit::File(*i, false);
                    }
                    return Hit::Dll(s.clone());
                }
                moved(Hit::Missing(s.clone()))
            }
            None if name.is_empty() => Hit::Ignore,
            None => moved(Hit::Ignore),
        }
    }
    /// What a TestStand step calls. TestStand looks beside the sequence first, then in its
    /// search directories, which are settings on each PC and so are not known here.
    fn step(&self, files: &[FileRec], base: &str, l: &Link) -> Hit {
        let (up, rest) = match &l.path {
            Some(LvPath::Rel { up, rest }) => (*up, rest.as_str()),
            // A full path. Only the file name can still match in this folder.
            Some(LvPath::Abs(p)) => (0, p.as_str()),
            _ => return self.resolve(files, base, l),
        };
        let name = file_name(rest);
        for v in platforms(rest) {
            if up > 0 {
                if let Some(i) = join(base, up, &v).ok().and_then(|p| self.at(&p)) {
                    return Hit::File(i, false);
                }
            }
            if let Some(i) = self.at(&v) {
                return Hit::File(i, false);
            }
        }
        if windows_dll(name) || teststand_file(rest) {
            return Hit::Ignore;
        }
        // By name. The longest matching end of the path decides between equals.
        let low = rest.to_lowercase();
        let inside = low.find(".lvlibp/").map(|i| &low[..i + 7]);
        let want: Vec<&str> = inside.unwrap_or(&low).rsplit('/').collect();
        let score = |i: u32| {
            let p = files[i as usize].path.to_lowercase();
            p.rsplit('/').zip(&want).take_while(|(a, b)| a == *b).count()
        };
        let all = want.first().and_then(|n| self.name.get(*n)).map_or(&[][..], |v| v);
        let best = all.iter().map(|&i| score(i)).max().unwrap_or(0);
        // Still equal: take the one that shares the most folders with the sequence.
        let near = |i: u32| files[i as usize].path.split('/').zip(base.split('/')).take_while(|(a, b)| a == b).count();
        let top = all.iter().copied().filter(|&i| score(i) == best);
        if let Some(i) = top.max_by_key(|&i| (near(i), std::cmp::Reverse(i))) {
            return Hit::File(i, false);
        }
        match up {
            0 => Hit::Missing(rest.to_string()),
            1 => Hit::Searched(rest.to_string()),
            _ => match join(base, up, rest) {
                Ok(p) => Hit::Missing(p),
                Err(p) => Hit::Outside(p),
            },
        }
    }
}
/// TestStand fills in `$(Platform)` when it runs.
fn platforms(p: &str) -> Vec<String> {
    if !p.contains("$(Platform)") {
        return vec![p.to_string()];
    }
    ["x64", "Win32", "x86"].iter().map(|x| p.replace("$(Platform)", x)).collect()
}
fn is_known_dll(n: &str) -> bool {
    windows_dll(n) || labview_dll(n)
}

struct Builder {
    nodes: Vec<Node>,
    key: Map<(NodeKind, String), u32>,
    edges: Set<Edge>,
    packages: Vec<Package>,
    pkg_ix: Map<Package, u32>,
    table: Table,
}
impl Builder {
    fn package(&mut self, p: Package) -> u32 {
        if let Some(&i) = self.pkg_ix.get(&p) {
            return i;
        }
        let i = self.packages.len() as u32;
        self.packages.push(p.clone());
        self.pkg_ix.insert(p, i);
        i
    }
    fn node(&mut self, kind: NodeKind, name: &str, path: String) -> (u32, bool) {
        let k = (kind, path.to_lowercase());
        if let Some(&i) = self.key.get(&k) {
            return (i, false);
        }
        let p = match kind {
            NodeKind::External => Some(self.table.of_path(&path)),
            NodeKind::Missing | NodeKind::Searched | NodeKind::Dll | NodeKind::ActiveX => self.table.of_name(name),
            _ => None,
        };
        let package = p.map(|p| self.package(p));
        let i = self.nodes.len() as u32;
        self.nodes.push(Node { kind, name: name.to_string(), path, package, installed: None, last_seen: None });
        self.key.insert(k, i);
        (i, true)
    }
    /// Adds the edges of one file. Returns external nodes seen for the first time.
    fn link(&mut self, ix: &Index, files: &[FileRec], from: u32, base: &str, links: &[Link]) -> Vec<u32> {
        let mut new = Vec::new();
        for l in links {
            let (to, moved) = match l.role {
                Role::Assembly => {
                    let Some(n) = l.name.first() else { continue };
                    if matches!(n.as_str(), "mscorlib" | "System") || n.starts_with("System.") {
                        continue;
                    }
                    let dll = format!("{n}.dll");
                    match ix.name.get(&dll.to_lowercase()).and_then(|v| v.first()) {
                        Some(&i) => (i, false),
                        None => {
                            let v = l.name.get(1).map_or(String::new(), |v| format!(" {v}"));
                            let id = self.node(NodeKind::Assembly, n, format!("{n}{v}")).0;
                            (id, false)
                        }
                    }
                }
                Role::ActiveX => {
                    let Some(g) = l.name.first().filter(|g| g.starts_with('{')) else { continue };
                    (self.node(NodeKind::ActiveX, g, g.clone()).0, false)
                }
                Role::Variable => {
                    let lib = l.name.iter().rev().nth(1).filter(|n| n.to_lowercase().ends_with(".lvlib"));
                    match lib.and_then(|n| ix.name.get(&n.to_lowercase())).and_then(|v| v.first()) {
                        Some(&i) => (i, false),
                        None => {
                            (self.node(NodeKind::Variable, l.name.last().map_or("", |s| s), l.name.join("/")).0, false)
                        }
                    }
                }
                _ => {
                    let want = |p: &str| file_name(p).to_string();
                    let step = files.get(from as usize).is_some_and(|f| f.kind == Kind::Sequence);
                    let hit = if step { ix.step(files, base, l) } else { ix.resolve(files, base, l) };
                    // Driver DLLs are installed system-wide, whatever folder the VI stores.
                    let hit = match hit {
                        // Installed VIs store system DLLs as if they sat in the same folder.
                        Hit::External(p) if l.role == Role::Dll && is_known_dll(file_name(&p)) => continue,
                        Hit::Missing(p) if l.role == Role::Dll && self.table.of_name(file_name(&p)).is_some() => {
                            Hit::Dll(file_name(&p).to_string())
                        }
                        h => h,
                    };
                    match hit {
                        Hit::Ignore => continue,
                        Hit::File(i, m) => (i, m),
                        Hit::External(p) => {
                            let (i, fresh) = self.node(NodeKind::External, &want(&p), p);
                            if fresh {
                                new.push(i);
                            }
                            (i, false)
                        }
                        Hit::Missing(p) => {
                            let i = self.node(NodeKind::Missing, &want(&p), p).0;
                            if let Some(LvPath::Abs(a)) = &l.path {
                                self.nodes[i as usize].last_seen = Some(a.clone());
                            }
                            (i, false)
                        }
                        Hit::Searched(p) => (self.node(NodeKind::Searched, &want(&p), p).0, false),
                        Hit::Outside(p) => (self.node(NodeKind::Outside, &want(&p), p).0, false),
                        Hit::Dll(n) => {
                            if is_known_dll(&n) {
                                continue;
                            }
                            (self.node(NodeKind::Dll, &n, n.clone()).0, false)
                        }
                    }
                }
            };
            if to != from {
                self.edges.insert(Edge { from, to, role: l.role, moved });
            }
        }
        new
    }
}

pub fn analyze(mut files: Vec<FileRec>, opt: Options) -> Analysis {
    files.sort_by(|a, b| a.path.cmp(&b.path));
    files.dedup_by(|a, b| a.path == b.path);
    let ix = Index::new(&files, opt.exists);
    let mut b = Builder {
        nodes: files
            .iter()
            .map(|f| Node {
                kind: NodeKind::File,
                name: f.name().to_string(),
                path: f.path.clone(),
                package: None,
                installed: None,
                last_seen: None,
            })
            .collect(),
        key: Map::default(),
        edges: Set::default(),
        packages: vec![],
        pkg_ix: Map::default(),
        table: opt.table.unwrap_or_default(),
    };
    let mut todo = Vec::new();
    for (i, f) in files.iter().enumerate() {
        todo.extend(b.link(&ix, &files, i as u32, &f.path, &f.links));
    }
    if let Some(inst) = opt.install {
        // Follow dependencies into the installation, one ring at a time.
        while !todo.is_empty() {
            let batch: Vec<String> = todo.iter().map(|&i| b.nodes[i as usize].path.clone()).collect();
            let load = |p: &String| -> (Option<bool>, Vec<Link>) {
                match inst.read(p) {
                    // Files with no links of their own, such as pictures, still count as found.
                    Look::Found(d) if crate::scan::wanted(p) || !file_name(p).contains('.') => {
                        (Some(true), crate::scan::scan(p, &d).into_iter().next().map_or(vec![], |r| r.links))
                    }
                    Look::Found(_) => (Some(true), vec![]),
                    Look::Absent => (Some(false), vec![]),
                    Look::Unknown => (None, vec![]),
                }
            };
            #[cfg(feature = "parallel")]
            let got: Vec<_> = {
                use rayon::prelude::*;
                batch.par_iter().map(load).collect()
            };
            #[cfg(not(feature = "parallel"))]
            let got: Vec<_> = batch.iter().map(load).collect();
            let mut next = Vec::new();
            for ((&i, base), (found, l)) in todo.iter().zip(&batch).zip(got) {
                b.nodes[i as usize].installed = found;
                // A plain library lists files that nothing here may use.
                let l: Vec<Link> = l.into_iter().filter(|l| l.role != Role::Member || loads_members(base)).collect();
                next.extend(b.link(&ix, &files, i, base, &l));
            }
            todo = next;
        }
    }
    let Builder { mut nodes, edges, packages, .. } = b;
    if let Some(ex) = opt.exists {
        for n in nodes.iter_mut().filter(|n| n.kind == NodeKind::Outside) {
            n.installed = Some(ex(&n.path));
        }
    }
    let mut edges: Vec<Edge> = edges.into_iter().collect();
    edges.sort_unstable();
    finish(files, nodes, edges, packages, opt.install.is_some())
}

fn finish(
    files: Vec<FileRec>,
    nodes: Vec<Node>,
    edges: Vec<Edge>,
    packages: Vec<Package>,
    installed: bool,
) -> Analysis {
    let n = nodes.len();
    let nf = files.len();
    let kind = |i: u32| files.get(i as usize).map(|f| f.kind);
    let loads = |e: &&Edge| e.role != Role::Member || loads_members(&nodes[e.from as usize].name);
    let load = Adj::build(n, edges.iter().filter(loads).map(|e| (e.from, e.to)));
    let users = Adj::build(n, edges.iter().filter(|e| e.role != Role::Member).map(|e| (e.to, e.from)));

    // --- versions
    let mut hist: BTreeMap<Version, u32> = BTreeMap::new();
    for f in files.iter().filter(|f| f.kind.is_vi() || f.kind.is_lib()) {
        if let Some(v) = f.version {
            *hist.entry(Version { fix: 0, ..v }).or_default() += 1;
        }
    }
    let versions: Vec<(Version, u32)> = hist.into_iter().collect();
    let minimum = versions.last().map(|v| v.0);

    // --- entry points and unused files
    let mut called = vec![false; n];
    let mut listed = vec![false; n];
    for e in &edges {
        match (e.role, kind(e.from)) {
            (Role::Member, Some(Kind::Project)) | (Role::Launch, _) => listed[e.to as usize] = true,
            (Role::Member | Role::Owner, _) => {}
            _ => called[e.to as usize] = true,
        }
    }
    let mut dynamic: Set<String> = Set::default();
    for f in files.iter().filter(|f| f.kind == Kind::Class) {
        dynamic.extend(f.overrides.iter().map(|o| o.to_lowercase()));
    }
    let has_project = files.iter().any(|f| f.kind == Kind::Project);
    let mut unused = Vec::new();
    let mut entries = Vec::new();
    for (i, f) in files.iter().enumerate() {
        let i = i as u32;
        if f.kind == Kind::Project {
            continue;
        }
        let idle = !called[i as usize];
        if listed[i as usize] && !f.kind.is_lib() || idle && f.kind.is_vi() && !has_project {
            entries.push(i);
        }
        let code = f.kind.is_vi() && f.kind != Kind::Template;
        if code && idle && !listed[i as usize] && has_project && !dynamic.contains(&f.name().to_lowercase()) {
            unused.push(i);
        }
    }
    if entries.is_empty() {
        entries = (0..nf as u32).filter(|&i| !called[i as usize] && files[i as usize].kind.is_vi()).collect();
    }
    let weight = dominated(&load, &entries, nf);

    // --- packages
    let mut by_pkg: BTreeMap<u32, (Set<u32>, Set<u32>)> = BTreeMap::new();
    for (i, nd) in nodes.iter().enumerate() {
        if let Some(p) = nd.package {
            let e = by_pkg.entry(p).or_default();
            e.0.insert(i as u32);
            e.1.extend(users.of(i as u32).iter().filter(|&&u| (u as usize) < nf));
        }
    }
    let sorted = |s: Set<u32>| {
        let mut v: Vec<u32> = s.into_iter().collect();
        v.sort_unstable();
        v
    };
    let mut needs: Vec<Need> =
        by_pkg.into_iter().map(|(package, (i, u))| Need { package, items: sorted(i), users: sorted(u) }).collect();
    needs.sort_by(|a, b| {
        let (p, q) = (&packages[a.package as usize], &packages[b.package as usize]);
        p.source.cmp(&q.source).then(b.users.len().cmp(&a.users.len())).then(p.name.cmp(&q.name))
    });

    let cycles = library_cycles(&files, &edges, nf);
    let mut a = Analysis {
        files,
        nodes,
        edges,
        packages,
        needs,
        load,
        users,
        findings: vec![],
        minimum,
        versions,
        cycles,
        entries,
        weight,
        unused,
        installed_scan: installed,
    };
    a.findings = findings(&a);
    a
}

/// A class or XControl loads all of its members. A plain library or a project does not.
fn loads_members(name: &str) -> bool {
    matches!(ext(name).as_str(), "lvclass" | "xctl")
}

/// Size of each node's dominator subtree: the files that load only because of it.
/// Uses the Cooper-Harvey-Kennedy algorithm.
fn dominated(g: &Adj, entries: &[u32], nf: usize) -> Vec<u32> {
    let n = g.ix.len() - 1;
    let root = n;
    let mut order = Vec::with_capacity(n + 1);
    let mut num = vec![usize::MAX; n + 1];
    let mut seen = vec![false; n + 1];
    let next = |x: usize| -> &[u32] {
        if x == root {
            entries
        } else {
            g.of(x as u32)
        }
    };
    let mut st = vec![(root, 0usize)];
    seen[root] = true;
    while let Some((x, i)) = st.pop() {
        if let Some(&y) = next(x).get(i) {
            st.push((x, i + 1));
            if !seen[y as usize] {
                seen[y as usize] = true;
                st.push((y as usize, 0));
            }
        } else {
            num[x] = order.len();
            order.push(x);
        }
    }
    let mut preds: Vec<Vec<u32>> = vec![vec![]; n + 1];
    for &x in &order {
        for &y in next(x) {
            preds[y as usize].push(x as u32);
        }
    }
    let mut idom = vec![usize::MAX; n + 1];
    idom[root] = root;
    let mut changed = true;
    while changed {
        changed = false;
        for &x in order.iter().rev().skip(1) {
            let mut new = usize::MAX;
            for &p in &preds[x] {
                let mut p = p as usize;
                if idom[p] == usize::MAX {
                    continue;
                }
                if new == usize::MAX {
                    new = p;
                    continue;
                }
                while p != new {
                    while num[p] < num[new] {
                        p = idom[p];
                    }
                    while num[new] < num[p] {
                        new = idom[new];
                    }
                }
            }
            if new != usize::MAX && idom[x] != new {
                idom[x] = new;
                changed = true;
            }
        }
    }
    let mut w = vec![0u32; n + 1];
    for &x in &order {
        w[x] += (x < nf) as u32;
        if x != root {
            let v = w[x];
            w[idom[x]] += v;
        }
    }
    w.truncate(n);
    w
}

/// Tarjan's algorithm without recursion. Returns groups of two or more.
pub fn components(g: &Adj) -> Vec<Vec<u32>> {
    let n = g.ix.len() - 1;
    let mut index = vec![u32::MAX; n];
    let mut low = vec![0u32; n];
    let mut on = vec![false; n];
    let (mut st, mut out, mut c) = (Vec::new(), Vec::new(), 0u32);
    for s in 0..n as u32 {
        if index[s as usize] != u32::MAX {
            continue;
        }
        let mut work = vec![(s, 0usize)];
        while let Some((x, i)) = work.pop() {
            let xi = x as usize;
            if i == 0 {
                index[xi] = c;
                low[xi] = c;
                c += 1;
                st.push(x);
                on[xi] = true;
            }
            if let Some(&y) = g.of(x).get(i) {
                work.push((x, i + 1));
                if index[y as usize] == u32::MAX {
                    work.push((y, 0));
                } else if on[y as usize] {
                    low[xi] = low[xi].min(index[y as usize]);
                }
                continue;
            }
            if let Some(&(p, _)) = work.last() {
                low[p as usize] = low[p as usize].min(low[xi]);
            }
            if low[xi] == index[xi] {
                let mut comp = Vec::new();
                while let Some(y) = st.pop() {
                    on[y as usize] = false;
                    comp.push(y);
                    if y == x {
                        break;
                    }
                }
                if comp.len() > 1 {
                    comp.sort_unstable();
                    out.push(comp);
                }
            }
        }
    }
    out.sort_by_key(|c| std::cmp::Reverse(c.len()));
    out
}

/// The library or class each file belongs to.
pub fn homes(files: &[FileRec], edges: &[Edge]) -> Vec<u32> {
    let nf = files.len();
    let mut home: Vec<u32> = (0..nf as u32).collect();
    for e in edges.iter().filter(|e| (e.to as usize) < nf && (e.from as usize) < nf) {
        if e.role == Role::Owner && files[e.from as usize].kind.is_vi() {
            home[e.from as usize] = e.to;
        }
    }
    home
}

fn library_cycles(files: &[FileRec], edges: &[Edge], nf: usize) -> Vec<Vec<u32>> {
    let home = homes(files, edges);
    let lib = |i: u32| files[i as usize].kind.is_lib();
    let mut s: Vec<(u32, u32)> = edges
        .iter()
        .filter(|e| (e.to as usize) < nf && (e.from as usize) < nf && !matches!(e.role, Role::Member | Role::Owner))
        .map(|e| (home[e.from as usize], home[e.to as usize]))
        .filter(|&(a, b)| a != b && lib(a) && lib(b))
        .collect();
    s.sort_unstable();
    s.dedup();
    components(&Adj::build(nf, s.iter().copied()))
}

fn findings(a: &Analysis) -> Vec<Finding> {
    use Severity::*;
    let mut out: Vec<Finding> = Vec::new();
    let nf = a.files.len();
    let mut add = |severity, code, nodes: Vec<u32>, one: &str, many: &str, fix| {
        if !nodes.is_empty() {
            let t = if nodes.len() == 1 { one } else { many };
            out.push(Finding { severity, code, title: t.replace('#', &nodes.len().to_string()), fix, nodes });
        }
    };
    let nodes = |f: &dyn Fn(&Node) -> bool| -> Vec<u32> {
        (0..a.nodes.len() as u32).filter(|&i| f(&a.nodes[i as usize])).collect()
    };
    let files =
        |f: &dyn Fn(&FileRec) -> bool| -> Vec<u32> { (0..nf as u32).filter(|&i| f(&a.files[i as usize])).collect() };
    let has = |bit: u32| move |f: &FileRec| f.flags & bit != 0;

    add(
        Error,
        "missing-file",
        nodes(&|n| n.kind == NodeKind::Missing),
        "1 file is missing",
        "# files are missing",
        "Get these from whoever sent the project, or fix the links in LabVIEW.",
    );
    add(
        Error,
        "not-installed",
        nodes(&|n| n.kind == NodeKind::External && n.installed == Some(false)),
        "1 LabVIEW library file is not installed here",
        "# LabVIEW library files are not installed here",
        "Install the packages these belong to.",
    );
    add(
        Warning,
        "not-beside-sequence",
        nodes(&|n| n.kind == NodeKind::Searched),
        "1 file that a TestStand sequence calls is not in this folder",
        "# files that TestStand sequences call are not in this folder",
        "TestStand will look in its search directories. If these belong to the project, add them to the folder.",
    );
    let lost: Vec<u32> = nodes(&|n| n.kind == NodeKind::Outside && n.installed != Some(true));
    add(
        Error,
        "outside-missing",
        lost,
        "1 file is expected outside this folder",
        "# files are expected outside this folder",
        "Scan the parent folder, or move the shared code inside the project.",
    );
    add(
        Warning,
        "outside-folder",
        nodes(&|n| n.kind == NodeKind::Outside && n.installed == Some(true)),
        "1 file lives outside this folder",
        "# files live outside this folder",
        "It works on this PC. Send the outside folder too, or the project breaks elsewhere.",
    );
    add(
        Error,
        "unreadable",
        files(&|f| f.error.is_some()),
        "1 file could not be read",
        "# files could not be read",
        "The file may be damaged, empty or a Git LFS pointer. Fetch it again.",
    );
    // 32-bit and 64-bit DLLs cannot be mixed in one process.
    let (x86, x64) = (files(&has(flag::X86)), files(&has(flag::X64)));
    if !x86.is_empty() && !x64.is_empty() {
        let mut v = x86.clone();
        v.extend(&x64);
        add(
            Warning,
            "mixed-bitness",
            v,
            "",
            "32-bit and 64-bit DLLs are mixed",
            "One LabVIEW can only load one kind. Check that each DLL has a build for the LabVIEW you use.",
        );
    } else {
        add(
            Info,
            "needs-32-bit",
            x86,
            "1 DLL needs 32-bit LabVIEW",
            "# DLLs need 32-bit LabVIEW",
            "Open the project in 32-bit LabVIEW, or get 64-bit builds.",
        );
        add(
            Info,
            "needs-64-bit",
            x64,
            "1 DLL needs 64-bit LabVIEW",
            "# DLLs need 64-bit LabVIEW",
            "Open the project in 64-bit LabVIEW, or get 32-bit builds.",
        );
    }
    let unknown: Vec<u32> = nodes(&|n| {
        n.kind == NodeKind::External && n.package.is_some_and(|p| a.packages[p as usize].source == Source::Unknown)
    });
    add(
        Warning,
        "unknown-package",
        unknown,
        "1 VI comes from an add-on Vines cannot name",
        "# VIs come from add-ons Vines cannot name",
        "Look up the folder name on vipm.io, then add it to your packages file.",
    );
    // Files saved in a newer LabVIEW than most of the project.
    let mut rel: BTreeMap<(u8, u8), u32> = BTreeMap::new();
    for (v, c) in &a.versions {
        *rel.entry(v.release()).or_default() += c;
    }
    if rel.len() > 1 {
        let common = rel.iter().max_by_key(|x| *x.1).map(|x| *x.0).unwrap_or_default();
        let code = |f: &FileRec| f.kind.is_vi() || f.kind.is_lib();
        add(
            Warning,
            "newer-version",
            files(&|f| code(f) && f.version.is_some_and(|v| v.release() > common)),
            "1 file was saved in a newer LabVIEW than the rest",
            "# files were saved in a newer LabVIEW than the rest",
            "These decide which LabVIEW can open the project. Save them for the older version, or move everything up.",
        );
    }
    let mut moved: Vec<u32> = a.edges.iter().filter(|e| e.moved).map(|e| e.to).collect();
    moved.sort_unstable();
    moved.dedup();
    add(
        Warning,
        "moved-file",
        moved,
        "1 file moved since its callers were saved",
        "# files moved since their callers were saved",
        "LabVIEW will search for these on every load. Open and save the callers to store the new paths.",
    );
    let abs: Vec<u32> = files(&|f| {
        f.links.iter().any(|l| matches!(&l.path, Some(LvPath::Abs(p)) if p.contains(":/") && l.role != Role::Assembly))
    });
    add(
        Warning,
        "absolute-path",
        abs,
        "1 file stores a full path from someone's PC",
        "# files store full paths from someone's PC",
        "Move the target into the project, so LabVIEW stores a relative path.",
    );
    // Two different files with one qualified name cannot be in memory together.
    let mut by: Map<String, Vec<u32>> = Map::default();
    for (i, f) in a.files.iter().enumerate() {
        if (f.kind.is_vi() || f.kind.is_lib()) && f.error.is_none() {
            by.entry(f.qualified().to_lowercase()).or_default().push(i as u32);
        }
    }
    let (mut differ, mut same) = (Vec::new(), Vec::new());
    for v in by.values().filter(|v| v.len() > 1) {
        let h = a.files[v[0] as usize].hash;
        if v.iter().all(|&i| a.files[i as usize].hash == h) { &mut same } else { &mut differ }.extend(v);
    }
    differ.sort_unstable();
    same.sort_unstable();
    add(
        Warning,
        "name-conflict",
        differ,
        "",
        "# files share a name with a different file",
        "LabVIEW can only load one of each. The wrong one may load. Rename them or put them in libraries.",
    );
    add(Info, "duplicate", same, "", "# files are exact copies of each other", "Keep one copy and share it.");
    let mut cyc: Vec<u32> = a.cycles.iter().flatten().copied().collect();
    cyc.sort_unstable();
    add(
        Warning,
        "library-cycle",
        cyc,
        "",
        "# libraries depend on each other in a loop",
        "Loading one loads them all, and none can be reused alone. Move the shared part to its own library.",
    );
    add(
        Warning,
        "breakpoint",
        files(&has(flag::BREAKPOINT)),
        "1 VI is set to suspend when called",
        "# VIs are set to suspend when called",
        "Turn off \"Suspend when called\" in VI Properties, Execution.",
    );
    add(
        Info,
        "saved-broken",
        files(&has(flag::BROKEN)),
        "1 VI was saved with a broken arrow",
        "# VIs were saved with a broken arrow",
        "Open them to see if the error is still there. Templates are often meant to be broken.",
    );
    add(
        Info,
        "no-diagram",
        files(&|f| f.flags & flag::NO_DIAGRAM != 0 && f.kind == Kind::Vi && f.flags & flag::POLYMORPHIC == 0),
        "1 VI has no block diagram",
        "# VIs have no block diagram",
        "These cannot be edited or recompiled for another LabVIEW version. Ask for the source.",
    );
    add(
        Info,
        "password",
        files(&has(flag::PASSWORD)),
        "1 VI is password protected",
        "# VIs are password protected",
        "You can run these but not see inside them.",
    );
    add(
        Info,
        "run-on-open",
        files(&has(flag::RUN_ON_OPEN)),
        "1 VI runs as soon as it is opened",
        "# VIs run as soon as they are opened",
        "To look without running it, drop it on a blank block diagram and open it from there.",
    );
    let src = files(&|f| f.kind.is_vi() && f.flags & flag::SOURCE_ONLY == 0 && f.error.is_none());
    let vis = files(&|f| f.kind.is_vi() && f.error.is_none()).len();
    if src.len() < vis || a.files.iter().any(|f| f.kind == Kind::Project && f.flags & flag::SOURCE_ONLY != 0) {
        add(
            Info,
            "compiled-code",
            src,
            "1 VI keeps compiled code in the file",
            "# VIs keep compiled code in the file",
            "Separate compiled code so that source control only shows real edits.",
        );
    }
    add(
        Info,
        "unused",
        a.unused.clone(),
        "1 VI has no callers",
        "# VIs have no callers",
        "Check that nothing opens them by path (VI Server, TestStand, plugins) before you delete them.",
    );
    out.sort_by_key(|f| f.severity);
    out
}

impl Analysis {
    /// Finds nodes by full path, path ending or name, ignoring case.
    pub fn find(&self, q: &str) -> Vec<u32> {
        let q = q.replace('\\', "/").to_lowercase();
        let q = q.trim_start_matches("./");
        let all = || (0..self.nodes.len() as u32).map(|i| (i, self.nodes[i as usize].path.to_lowercase()));
        for test in [
            &(|p: &str| p == q) as &dyn Fn(&str) -> bool,
            &|p: &str| p.ends_with(q) && p[..p.len() - q.len()].ends_with('/'),
            &|p: &str| file_name(p).starts_with(q),
            &|p: &str| file_name(p).contains(q),
        ] {
            let v: Vec<u32> = all().filter(|(_, p)| test(p)).map(|x| x.0).collect();
            if !v.is_empty() {
                return v;
            }
        }
        vec![]
    }
    /// Packages that do not come with LabVIEW.
    pub fn to_install(&self) -> impl Iterator<Item = (&Need, &Package)> {
        self.needs.iter().map(|n| (n, &self.packages[n.package as usize])).filter(|(_, p)| p.source != Source::LabVIEW)
    }
    pub fn count(&self, s: Severity) -> usize {
        self.findings.iter().filter(|f| f.severity == s).count()
    }
}
