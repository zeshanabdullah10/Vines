//! `vines-cli`: what does this LabVIEW project need?

mod disk;
mod rules;

use rules::Rules;
use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Instant;
use vines_core::analyze::*;
use vines_core::model::*;
use vines_core::pkg::{Source, Table};
use vines_core::report;
use vines_core::util::Set;

const HELP: &str = "\
vines: what does this LabVIEW project need? Reads the files directly. LabVIEW is not required.

USAGE
  vines-cli [COMMAND] [ARGS] [--in FOLDER]

LOOK
  scan [FOLDER]        What it needs, what is missing and what to fix (default)
  tree NAME            What a VI loads, as a tree (--depth N)
  uses NAME            Who calls this
  impact NAME          Everything that could break if this changes
  why FROM TO          The shortest chain of calls from one to the other
  heavy                Which files drag in the most
  cycles               Libraries that depend on each other in a loop

SHARE
  needs [FOLDER]       A Requirements section for your README
  graph [FOLDER]       Library graph (--as dot, mermaid or csv)
  json [FOLDER]        Everything, for scripts

GUARD
  check [FOLDER]       Exit code 1 if a rule in vines.conf is broken (--sarif FILE, --init)
  diff OLD [NEW]       What changed. OLD is a folder, a zip or a git revision

OPTIONS
  --in FOLDER          Project folder or zip, for commands that take a NAME (default: here)
  --labview WHICH      Also check an installed LabVIEW: auto, 2024, 2024-32 or a folder
  --packages FILE      Extra rules that name your own toolkits
  -o, --out FILE       Write to a file
  -h, --help           Show this
  -V, --version        Show the version
";

#[derive(Default)]
struct Args {
    cmd: String,
    pos: Vec<String>,
    dir: Option<PathBuf>,
    labview: Option<String>,
    packages: Option<PathBuf>,
    out: Option<PathBuf>,
    format: Option<String>,
    sarif: Option<PathBuf>,
    depth: Option<usize>,
    init: bool,
    baseline: Option<PathBuf>,
}

fn parse() -> Result<Args, String> {
    const CMDS: [&str; 12] =
        ["scan", "tree", "uses", "impact", "why", "heavy", "cycles", "needs", "graph", "json", "check", "diff"];
    let mut a = Args::default();
    let mut it = std::env::args().skip(1).peekable();
    while let Some(x) = it.next() {
        let mut val = |n: &str| it.next().ok_or_else(|| format!("{n} needs a value"));
        match x.as_str() {
            "-h" | "--help" | "help" if a.cmd.is_empty() || x.starts_with('-') => {
                print!("{HELP}");
                std::process::exit(0)
            }
            "-V" | "--version" => {
                println!("vines-cli {}", env!("CARGO_PKG_VERSION"));
                std::process::exit(0)
            }
            "--in" => a.dir = Some(val("--in")?.into()),
            "--labview" => a.labview = Some(val("--labview")?),
            "--packages" => a.packages = Some(val("--packages")?.into()),
            "-o" | "--out" => a.out = Some(val("--out")?.into()),
            "--as" => a.format = Some(val("--as")?),
            "--sarif" => a.sarif = Some(val("--sarif")?.into()),
            "--baseline" => a.baseline = Some(val("--baseline")?.into()),
            "--depth" => a.depth = Some(val("--depth")?.parse().map_err(|_| "--depth needs a number")?),
            "--init" => a.init = true,
            _ if x.starts_with('-') && x.len() > 1 => {
                return Err(format!("unknown option `{x}`. Try `vines-cli --help`."))
            }
            _ if a.cmd.is_empty() && CMDS.contains(&x.as_str()) => a.cmd = x,
            _ => {
                if a.cmd.is_empty() {
                    a.cmd = "scan".into();
                }
                a.pos.push(x)
            }
        }
    }
    if a.cmd.is_empty() {
        a.cmd = "scan".into();
    }
    Ok(a)
}

/// `println!` stops the program when the reader goes away, as in `vines-cli scan | more`.
macro_rules! println {
    ($($t:tt)*) => {{ let _ = writeln!(std::io::stdout(), $($t)*); }};
}
macro_rules! print {
    ($($t:tt)*) => {{ let _ = write!(std::io::stdout(), $($t)*); }};
}

/// ANSI colours, only when a person is looking.
struct Paint(bool);
impl Paint {
    fn new() -> Paint {
        let on = std::io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none();
        Paint(on && enable_ansi())
    }
    fn c(&self, code: &str, s: &str) -> String {
        if self.0 {
            format!("\x1b[{code}m{s}\x1b[0m")
        } else {
            s.to_string()
        }
    }
    fn bold(&self, s: &str) -> String {
        self.c("1", s)
    }
    fn dim(&self, s: &str) -> String {
        self.c("2", s)
    }
}

/// Older Windows consoles need to be told to understand ANSI colours.
#[cfg(windows)]
fn enable_ansi() -> bool {
    #[link(name = "kernel32")]
    extern "system" {
        fn GetStdHandle(n: u32) -> isize;
        fn GetConsoleMode(h: isize, m: *mut u32) -> i32;
        fn SetConsoleMode(h: isize, m: u32) -> i32;
        fn SetConsoleOutputCP(cp: u32) -> i32;
    }
    // SAFETY: plain Win32 calls. The handle is checked by GetConsoleMode and `m` is a valid local.
    unsafe {
        SetConsoleOutputCP(65001);
        let h = GetStdHandle(-11i32 as u32);
        let mut m = 0;
        GetConsoleMode(h, &mut m) != 0 && SetConsoleMode(h, m | 4) != 0
    }
}
#[cfg(not(windows))]
fn enable_ansi() -> bool {
    true
}

/// True when Windows opened a console just for this program: a double-click, or a folder
/// dropped on the icon. That window closes the moment the program ends.
#[cfg(windows)]
fn own_window() -> bool {
    #[link(name = "kernel32")]
    extern "system" {
        fn GetConsoleProcessList(list: *mut u32, count: u32) -> u32;
    }
    let mut l = [0u32; 4];
    // SAFETY: the pointer and the length describe the same live array.
    std::io::stdout().is_terminal() && unsafe { GetConsoleProcessList(l.as_mut_ptr(), 4) } == 1
}
#[cfg(not(windows))]
fn own_window() -> bool {
    false
}

fn main() -> ExitCode {
    let own = own_window();
    let code = if own && std::env::args().len() == 1 {
        println!("Vines tells you what a LabVIEW project needs.\n");
        println!("Drop a project folder on vines.exe, or type this in a terminal:\n");
        println!("  vines-cli \"C:\\path\\to\\project\"\n  vines-cli --help");
        ExitCode::SUCCESS
    } else {
        match parse().and_then(run) {
            Ok(c) => c,
            Err(e) => {
                eprintln!("vines-cli: {e}");
                ExitCode::from(2)
            }
        }
    };
    if own {
        println!("\nPress Enter to close.");
        let _ = std::io::stdin().read_line(&mut String::new());
    }
    code
}

fn table(a: &Args, dir: &Path) -> Result<Table, String> {
    let mut t = Table::default();
    let auto = dir.join("vines-packages.txt");
    for p in a.packages.iter().chain(auto.is_file().then_some(&auto)) {
        let s = std::fs::read_to_string(p).map_err(|e| format!("cannot read {}: {e}", p.display()))?;
        t.add(&s).map_err(|e| format!("{}: {e}", p.display()))?;
    }
    Ok(t)
}

fn load(a: &Args, dir: &Path) -> Result<Analysis, String> {
    let recs = disk::read_any(dir)?;
    let lv = match &a.labview {
        Some(w) => {
            let min = recs.iter().filter(|f| f.kind.is_vi()).filter_map(|f| f.version).max().map(|v| v.product());
            Some(disk::LabView::open(w, min)?)
        }
        None => None,
    };
    if let Some(l) = &lv {
        eprintln!("Checking against {}", l.dir.display());
    }
    let exists = |p: &str| dir.join(p).exists();
    Ok(analyze(
        recs,
        Options {
            table: Some(table(a, dir)?),
            install: lv.as_ref().map(|l| l as &dyn Install),
            exists: dir.is_dir().then_some(&exists as &dyn Fn(&str) -> bool),
        },
    ))
}

fn title(dir: &Path, a: &Analysis) -> String {
    let mut p = a.files.iter().filter(|f| f.kind == Kind::Project);
    if let (Some(x), None) = (p.next(), p.next()) {
        return x.name().trim_end_matches(".lvproj").to_string();
    }
    dir.canonicalize()
        .ok()
        .and_then(|p| p.file_name().map(|s| s.to_string_lossy().into_owned()))
        .unwrap_or_else(|| "project".into())
}

fn emit(a: &Args, s: &str) -> Result<(), String> {
    match &a.out {
        Some(p) => {
            std::fs::write(p, s).map_err(|e| format!("cannot write {}: {e}", p.display()))?;
            eprintln!("Wrote {}", p.display());
        }
        None => {
            // A closed pipe (`| head`) is not an error worth reporting.
            let _ = std::io::stdout().write_all(s.as_bytes());
        }
    }
    Ok(())
}

/// Finds exactly one node, or explains the choice.
fn one(an: &Analysis, q: &str) -> Result<u32, String> {
    let v = an.find(q);
    match v.len() {
        0 => Err(format!("nothing here is called `{q}`")),
        1 => Ok(v[0]),
        n => {
            let l: Vec<String> = v.iter().take(8).map(|&i| format!("  {}", an.nodes[i as usize].path)).collect();
            let more = if n > 8 { format!("\n  and {} more", n - 8) } else { String::new() };
            Err(format!("`{q}` matches {n} files. Give more of the path:\n{}{more}", l.join("\n")))
        }
    }
}

fn run(a: Args) -> Result<ExitCode, String> {
    let named = matches!(a.cmd.as_str(), "tree" | "uses" | "impact" | "why" | "diff");
    let want = match a.cmd.as_str() {
        "tree" | "uses" | "impact" => (1, 1),
        "why" => (2, 2),
        "diff" => (1, 2),
        _ => (0, 1),
    };
    if a.pos.len() < want.0 || a.pos.len() > want.1 {
        return Err(format!("`{}` takes {} argument(s). Try `vines-cli --help`.", a.cmd, want.1));
    }
    let first = if named { None } else { a.pos.first().map(PathBuf::from) };
    let dir = first.or(a.dir.clone()).unwrap_or_else(|| ".".into());
    let p = Paint::new();
    if a.cmd == "check" && a.init {
        let f = dir.join("vines.conf");
        if f.exists() {
            return Err(format!("{} already exists", f.display()));
        }
        std::fs::write(&f, rules::EXAMPLE).map_err(|e| e.to_string())?;
        println!("Wrote {}", f.display());
        return Ok(ExitCode::SUCCESS);
    }
    let t = Instant::now();
    if a.cmd == "diff" {
        return diff(&a, &dir, &p);
    }
    let an = load(&a, &dir)?;
    let name = title(&dir, &an);
    let mut o = String::new();
    match a.cmd.as_str() {
        "scan" => summary(&an, &name, &p, t),
        "json" => o = report::json(&an, &name) + "\n",
        "needs" => o = report::markdown(&an, &name),
        "graph" => {
            o = match a.format.as_deref().unwrap_or("dot") {
                "dot" => report::dot(&an),
                "mermaid" => report::mermaid(&an),
                "csv" => report::csv(&an),
                x => return Err(format!("unknown graph format `{x}`. Use dot, mermaid or csv.")),
            }
        }
        "check" => return check(&a, &an, &dir, &p),
        "cycles" => {
            for (i, c) in an.cycles.iter().enumerate() {
                println!("{}", p.bold(&format!("Loop {} ({} libraries)", i + 1, c.len())));
                print!("{}", loop_detail(&an, c));
            }
            if an.cycles.is_empty() {
                println!("No loops. Every library can be loaded without dragging in one that needs it back.");
            }
        }
        "heavy" => {
            let mut v: Vec<usize> = (0..an.files.len()).filter(|&i| an.weight[i] > 1).collect();
            v.sort_by_key(|&i| std::cmp::Reverse(an.weight[i]));
            println!("Files that load only because of this one, itself included:\n");
            for i in v.into_iter().take(25) {
                println!("{:6}  {}", an.weight[i], an.files[i].path);
            }
        }
        "uses" | "impact" => {
            let n = one(&an, &a.pos[0])?;
            let mut v: Vec<u32> = if a.cmd == "uses" {
                an.users.of(n).to_vec()
            } else {
                let r = an.users.reach(&[n]);
                (0..an.nodes.len() as u32).filter(|&i| r[i as usize] && i != n).collect()
            };
            v.sort_unstable();
            v.dedup();
            let what = if a.cmd == "uses" { "used by" } else { "changes to this can reach" };
            println!(
                "{}: {what} {} file{}",
                p.bold(&an.nodes[n as usize].path),
                v.len(),
                if v.len() == 1 { "" } else { "s" }
            );
            for i in v {
                println!("  {}", an.nodes[i as usize].path);
            }
        }
        "why" => {
            let (x, y) = (one(&an, &a.pos[0])?, one(&an, &a.pos[1])?);
            match an.load.path(x, y) {
                None => println!("{} does not need {}.", an.nodes[x as usize].name, an.nodes[y as usize].name),
                Some(v) => {
                    println!("{}", p.bold(&an.nodes[v[0] as usize].path));
                    for (k, w) in v.windows(2).enumerate() {
                        let r = an.edges.iter().find(|e| e.from == w[0] && e.to == w[1]).map_or("", |e| e.role.tag());
                        println!("{}{} {}", "   ".repeat(k), p.dim(&format!("└─ {r}")), an.nodes[w[1] as usize].path);
                    }
                }
            }
        }
        "tree" => {
            let n = one(&an, &a.pos[0])?;
            println!("{}", p.bold(&an.nodes[n as usize].path));
            let mut seen: Set<u32> = Set::default();
            seen.insert(n);
            tree(&an, n, "", a.depth.unwrap_or(4), &mut seen, &p);
        }
        _ => unreachable!(),
    }
    if !o.is_empty() {
        emit(&a, &o)?;
    }
    Ok(ExitCode::SUCCESS)
}

fn tree(an: &Analysis, n: u32, pre: &str, depth: usize, seen: &mut Set<u32>, p: &Paint) {
    if depth == 0 {
        return;
    }
    let mut k: Vec<u32> = an.load.of(n).to_vec();
    k.sort_unstable();
    k.dedup();
    for (i, &c) in k.iter().enumerate() {
        let last = i + 1 == k.len();
        let nd = &an.nodes[c as usize];
        let new = seen.insert(c);
        let mark = match nd.kind {
            NodeKind::Missing | NodeKind::Outside => p.c("31", " (missing)"),
            NodeKind::Searched => p.c("33", " (not in this folder)"),
            NodeKind::External => {
                p.dim(&nd.package.map_or(String::new(), |q| format!(" ({})", an.packages[q as usize].name)))
            }
            _ if !new && !an.load.of(c).is_empty() => p.dim(" (shown above)"),
            _ => String::new(),
        };
        println!("{pre}{} {}{mark}", if last { "└─" } else { "├─" }, nd.name);
        if new {
            tree(an, c, &format!("{pre}{}", if last { "   " } else { "│  " }), depth - 1, seen, p);
        }
    }
}

/// One example call for each pair of libraries in a loop.
fn loop_detail(an: &Analysis, c: &[u32]) -> String {
    let home = homes(&an.files, &an.edges);
    let mut seen: Set<(u32, u32)> = Set::default();
    let mut o = String::new();
    for e in &an.edges {
        if e.from as usize >= home.len() || e.to as usize >= home.len() || matches!(e.role, Role::Member | Role::Owner)
        {
            continue;
        }
        let k = (home[e.from as usize], home[e.to as usize]);
        if k.0 != k.1 && c.contains(&k.0) && c.contains(&k.1) && seen.insert(k) {
            let n = |i: u32| &an.nodes[i as usize].name;
            o += &format!("  {} needs {}\n     because {} {} {}\n", n(k.0), n(k.1), n(e.from), e.role.tag(), n(e.to));
        }
    }
    o
}

fn summary(an: &Analysis, name: &str, p: &Paint, t: Instant) {
    let (ok, v) = report::verdict(an);
    println!("\n{}  {}", p.bold(name), p.dim(&format!("{} files in {} ms", an.files.len(), t.elapsed().as_millis())));
    println!("{}\n", p.c(if ok { "32;1" } else { "31;1" }, &v));
    let packs: Vec<_> = an.to_install().collect();
    if !packs.is_empty() {
        println!("{}", p.bold("Install first"));
        let w = packs.iter().map(|x| x.1.name.chars().count()).max().unwrap_or(0).min(48);
        for (n, k) in packs {
            let state = if an.installed_scan {
                let is = |w: Option<bool>| n.items.iter().any(|&i| an.nodes[i as usize].installed == w);
                if is(Some(false)) {
                    p.c("31", "NOT FOUND  ")
                } else if is(None) {
                    p.dim("unchecked  ")
                } else {
                    p.c("32", "installed  ")
                }
            } else {
                String::new()
            };
            let how = if k.source == Source::Unknown { p.c("33", k.source.how()) } else { p.dim(k.source.how()) };
            println!("  {state}{:w$}  {how}, used by {}", k.name, n.users.len());
        }
        println!();
    }
    for f in &an.findings {
        let c = match f.severity {
            Severity::Error => "31",
            Severity::Warning => "33",
            Severity::Info => "36",
        };
        println!("{} {}", p.c(c, &format!("{:>7}", f.severity.tag())), p.bold(&f.title));
        let show = if f.severity == Severity::Info { 3 } else { 6 };
        for &i in f.nodes.iter().take(show) {
            let n = &an.nodes[i as usize];
            let by = an.users.of(i).iter().find(|&&u| (u as usize) < an.files.len());
            let note = match (n.kind, by) {
                (NodeKind::File, _) | (_, None) => String::new(),
                (_, Some(&u)) => format!("  needed by {}", an.nodes[u as usize].path),
            };
            println!("          {}{}", n.path, p.dim(&note));
        }
        if f.nodes.len() > show {
            println!("          {}", p.dim(&format!("and {} more", f.nodes.len() - show)));
        }
        println!("          {}", p.dim(f.fix));
    }
    if an.findings.is_empty() {
        println!("Nothing to fix.");
    }
    println!();
}

fn check(a: &Args, an: &Analysis, dir: &Path, p: &Paint) -> Result<ExitCode, String> {
    let f = dir.join("vines.conf");
    let src = if f.is_file() { std::fs::read_to_string(&f).map_err(|e| e.to_string())? } else { String::new() };
    let mut bad = Rules::parse(&src)?.run(an);
    if let Some(s) = &a.sarif {
        std::fs::write(s, report::sarif(an)).map_err(|e| format!("cannot write {}: {e}", s.display()))?;
    }
    if let Some(b) = &a.baseline {
        // First run records today's problems. Later runs only report new ones.
        let key = |x: &(String, String, String)| format!("{}|{}|{}", x.0, x.1, x.2);
        if b.is_file() {
            let old = std::fs::read_to_string(b).map_err(|e| e.to_string())?;
            let old: Set<&str> = old.lines().collect();
            bad.retain(|x| !old.contains(key(x).as_str()));
        } else {
            let s: Vec<String> = bad.iter().map(key).collect();
            std::fs::write(b, s.join("\n") + "\n").map_err(|e| e.to_string())?;
            println!("Recorded {} known problem(s) in {}. New ones will fail from now on.", bad.len(), b.display());
            return Ok(ExitCode::SUCCESS);
        }
    }
    for (c, f, m) in &bad {
        println!("{} {f}\n     {m}", p.c("31", c));
    }
    if bad.is_empty() {
        println!("{}", p.c("32", "All rules pass."));
        return Ok(ExitCode::SUCCESS);
    }
    println!("\n{}", p.bold(&format!("{} problem(s)", bad.len())));
    Ok(ExitCode::from(1))
}

fn diff(a: &Args, dir: &Path, p: &Paint) -> Result<ExitCode, String> {
    let get = |s: &str| -> Result<Vec<FileRec>, String> {
        let q = Path::new(s);
        if q.exists() {
            disk::read_any(q)
        } else {
            disk::read_rev(dir, s)
        }
    };
    let make = |r| -> Result<Analysis, String> {
        Ok(analyze(r, Options { table: Some(table(a, dir)?), ..Default::default() }))
    };
    let old = make(get(&a.pos[0])?)?;
    let new = make(match a.pos.get(1) {
        Some(n) => get(n)?,
        None => disk::read_any(dir)?,
    })?;
    let mut any = false;
    let mut show = |what: &str, x: Set<String>, y: Set<String>| {
        let mut add: Vec<&String> = y.difference(&x).collect();
        let mut del: Vec<&String> = x.difference(&y).collect();
        add.sort();
        del.sort();
        if add.is_empty() && del.is_empty() {
            return;
        }
        any = true;
        println!("{}", p.bold(what));
        for s in add {
            println!("  {}", p.c("32", &format!("+ {s}")));
        }
        for s in del {
            println!("  {}", p.c("31", &format!("- {s}")));
        }
        println!();
    };
    let packs = |a: &Analysis| a.to_install().map(|x| x.1.name.clone()).collect::<Set<_>>();
    let mins = |a: &Analysis| a.minimum.map(|m| m.product()).into_iter().collect::<Set<_>>();
    let finds = |a: &Analysis| {
        a.findings
            .iter()
            .filter(|f| f.severity != Severity::Info)
            .flat_map(|f| f.nodes.iter().map(|&n| format!("{}: {}", f.code, a.nodes[n as usize].path)))
            .collect::<Set<_>>()
    };
    let files = |a: &Analysis| a.files.iter().map(|f| f.path.clone()).collect::<Set<_>>();
    let g = |a: &Analysis| {
        let n = |i: u32| a.files[i as usize].name().to_string();
        report::grouped(a)
            .1
            .iter()
            .filter(|(x, y, _)| a.files[*x as usize].kind.is_lib() && a.files[*y as usize].kind.is_lib())
            .map(|&(x, y, _)| format!("{} -> {}", n(x), n(y)))
            .collect::<Set<_>>()
    };
    show("Oldest LabVIEW that opens it", mins(&old), mins(&new));
    show("Add-ons to install", packs(&old), packs(&new));
    show("Problems", finds(&old), finds(&new));
    show("Links between libraries", g(&old), g(&new));
    show("Files", files(&old), files(&new));
    if !any {
        println!("No change in what this project needs.");
    }
    Ok(ExitCode::SUCCESS)
}
