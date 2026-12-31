//! Turns an [`Analysis`] into JSON, Markdown, SARIF, Graphviz and Mermaid.

use crate::analyze::*;
use crate::json::Json;
use crate::model::*;
use crate::pkg::Source;
use std::fmt::Write;

/// One sentence that answers "can I open this?".
pub fn verdict(a: &Analysis) -> (bool, String) {
    let gone = a
        .findings
        .iter()
        .filter(|f| matches!(f.code, "missing-file" | "outside-missing"))
        .map(|f| f.nodes.len())
        .sum::<usize>();
    let packs = a.to_install().filter(|(n, _)| !have(a, n)).count();
    let lv = a.minimum.map_or("LabVIEW".into(), |v| v.product());
    let s = |n: usize| if n == 1 { "" } else { "s" };
    match (gone, packs) {
        _ if a.files.is_empty() => (false, "No LabVIEW files found here.".into()),
        (0, 0) => (true, format!("Ready to open in {lv} or newer.")),
        (0, p) => (!a.installed_scan, format!("Opens in {lv} or newer once you install {p} add-on{}.", s(p))),
        (g, 0) => (
            false,
            format!("Not ready: {g} file{} missing. Needs {lv} or newer.", if g == 1 { " is" } else { "s are" }),
        ),
        (g, p) => (
            false,
            format!(
                "Not ready: {g} file{} missing. Needs {lv} or newer and {p} add-on{}.",
                if g == 1 { " is" } else { "s are" },
                s(p)
            ),
        ),
    }
}
/// True when an installation was checked and nothing from this package was absent.
fn have(a: &Analysis, n: &Need) -> bool {
    a.installed_scan && n.items.iter().all(|&i| a.nodes[i as usize].installed != Some(false))
}

pub fn json(a: &Analysis, name: &str) -> String {
    let mut j = Json::default();
    j.open('{').kv("tool", "vines").kv("version", env!("CARGO_PKG_VERSION")).kv("name", name);
    let (ok, v) = verdict(a);
    j.key("ready").bool(ok).kv("verdict", &v).kn("files", a.files.len() as i64);
    match a.minimum {
        Some(m) => j.kv("minimumLabVIEW", &m.product()),
        None => j.key("minimumLabVIEW").null(),
    };
    j.key("installChecked").bool(a.installed_scan);
    j.key("versions").open('[');
    for (v, n) in &a.versions {
        j.open('{')
            .kv("name", &v.product())
            .kv("version", &format!("{}.{}", v.major, v.minor))
            .kn("files", *n)
            .close('}');
    }
    j.close(']').key("roles").open('[');
    for r in Role::ALL {
        j.str(r.tag());
    }
    j.close(']').key("flags").open('[');
    for (_, n) in flag::NAMES {
        j.str(n);
    }
    j.close(']').key("packages").open('[');
    for p in &a.packages {
        j.open('{').kv("name", &p.name).kv("source", p.source.tag()).kv("how", p.source.how());
        if let Some(i) = &p.id {
            j.kv("id", i);
        }
        j.close('}');
    }
    j.close(']').key("needs").open('[');
    for n in &a.needs {
        j.open('{').kn("package", n.package).nums("items", &n.items).nums("users", &n.users);
        if a.installed_scan {
            j.key("installed").bool(have(a, n));
        }
        j.close('}');
    }
    j.close(']').key("nodes").open('[');
    for (i, n) in a.nodes.iter().enumerate() {
        j.open('{').kv("name", &n.name).kv("path", &n.path).kv("kind", n.kind.tag());
        if let Some(p) = n.package {
            j.kn("package", p);
        }
        if let Some(x) = n.installed {
            j.key("installed").bool(x);
        }
        if let Some(l) = &n.last_seen {
            j.kv("lastSeen", l);
        }
        if let Some(f) = a.files.get(i) {
            j.kv("type", f.kind.tag()).kn("size", f.size).kn("weight", a.weight[i]);
            if let Some(v) = f.version {
                j.kv("version", &v.product());
            }
            if let Some(s) = &f.saved_by {
                j.kv("savedBy", s);
            }
            if f.flags != 0 {
                j.kn("flags", f.flags);
            }
            if !f.owner.is_empty() {
                j.kv("library", &f.owner.join(":"));
            }
            if !f.complete {
                j.key("partial").bool(true);
            }
            if let Some(e) = &f.error {
                j.kv("error", e);
            }
        }
        j.close('}');
    }
    // Edges are flat to keep big reports small: from, to, role, moved.
    j.close(']').key("edges").open('[');
    for e in &a.edges {
        j.num(e.from)
            .num(e.to)
            .num(Role::ALL.iter().position(|r| *r == e.role).unwrap_or(0) as i64)
            .num(e.moved as i64);
    }
    j.close(']').key("findings").open('[');
    for f in &a.findings {
        j.open('{').kv("severity", f.severity.tag()).kv("code", f.code).kv("title", &f.title).kv("fix", f.fix);
        j.nums("nodes", &f.nodes).close('}');
    }
    j.close(']').key("cycles").open('[');
    for c in &a.cycles {
        j.open('[');
        for &x in c {
            j.num(x);
        }
        j.close(']');
    }
    j.close(']').nums("entries", &a.entries).nums("unused", &a.unused);
    j.nums("home", &homes(&a.files, &a.edges));
    j.key("projects").open('[');
    for f in &a.files {
        if let Some(p) = &f.project {
            j.open('{').kv("path", &f.path).kn("recorded", p.recorded.len() as i64);
            for (k, l) in [("builds", &p.builds), ("targets", &p.targets)] {
                j.key(k).open('[');
                for (n, t) in l {
                    j.open('{').kv("name", n).kv("type", t).close('}');
                }
                j.close(']');
            }
            j.close('}');
        }
    }
    j.close(']').close('}');
    j.out
}

/// A "Requirements" section to paste into a README.
pub fn markdown(a: &Analysis, name: &str) -> String {
    let mut o = String::new();
    let _ = writeln!(o, "## Requirements for {name}\n");
    if let Some(m) = a.minimum {
        let _ = writeln!(o, "- **{}** or newer", m.product());
    }
    for (n, p) in a.to_install() {
        let id = p.id.as_ref().map_or(String::new(), |i| format!(" (`{i}`)"));
        let how = if p.source == Source::Unknown { "not recognised, check vipm.io" } else { p.source.how() };
        let _ = writeln!(
            o,
            "- {}{id}: {how}, used by {} file{}",
            p.name,
            n.users.len(),
            if n.users.len() == 1 { "" } else { "s" }
        );
    }
    let miss: Vec<&Node> = a
        .nodes
        .iter()
        .filter(|n| matches!(n.kind, NodeKind::Missing | NodeKind::Outside) && n.installed != Some(true))
        .collect();
    if !miss.is_empty() {
        let _ = writeln!(o, "\n### Missing files\n");
        for n in miss {
            let s = n.last_seen.as_ref().map_or(String::new(), |l| format!(", last seen at `{l}`"));
            let _ = writeln!(o, "- `{}`{s}", n.path);
        }
    }
    let f: Vec<&Finding> =
        a.findings.iter().filter(|f| f.severity != Severity::Info && f.code != "missing-file").collect();
    if !f.is_empty() {
        let _ = writeln!(o, "\n### Worth fixing\n");
        for f in f {
            let _ = writeln!(o, "- {}. {}", f.title, f.fix);
        }
    }
    o
}

pub fn sarif(a: &Analysis) -> String {
    let mut j = Json::default();
    j.open('{').kv("$schema", "https://json.schemastore.org/sarif-2.1.0.json").kv("version", "2.1.0");
    j.key("runs").open('[').open('{').key("tool").open('{').key("driver").open('{');
    j.kv("name", "Vines").kv("version", env!("CARGO_PKG_VERSION")).key("rules").open('[');
    for f in &a.findings {
        j.open('{').kv("id", f.code).key("shortDescription").open('{').kv("text", &f.code.replace('-', " ")).close('}');
        j.key("help").open('{').kv("text", f.fix).close('}').close('}');
    }
    j.close(']').close('}').close('}').key("results").open('[');
    for f in &a.findings {
        let level = match f.severity {
            Severity::Error => "error",
            Severity::Warning => "warning",
            Severity::Info => "note",
        };
        for &n in &f.nodes {
            // A missing file has no location of its own, so report it at its callers.
            let at: Vec<u32> = if (n as usize) < a.files.len() {
                vec![n]
            } else {
                a.users.of(n).iter().copied().filter(|&u| (u as usize) < a.files.len()).collect()
            };
            for u in at {
                let msg =
                    if u == n { f.fix.to_string() } else { format!("Needs {}. {}", a.nodes[n as usize].path, f.fix) };
                j.open('{')
                    .kv("ruleId", f.code)
                    .kv("level", level)
                    .key("message")
                    .open('{')
                    .kv("text", &msg)
                    .close('}');
                j.key("locations")
                    .open('[')
                    .open('{')
                    .key("physicalLocation")
                    .open('{')
                    .key("artifactLocation")
                    .open('{');
                j.kv("uri", &uri(&a.nodes[u as usize].path)).close('}').close('}').close('}').close(']').close('}');
            }
        }
    }
    j.close(']').close('}').close(']').close('}');
    j.out
}
fn uri(p: &str) -> String {
    let mut o = String::new();
    for b in p.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'/' | b'-' | b'_' | b'.' | b'~' => o.push(b as char),
            _ => {
                let _ = write!(o, "%{b:02X}");
            }
        }
    }
    o
}

/// Edges between libraries, with VIs folded into the library that owns them.
pub fn grouped(a: &Analysis) -> (Vec<u32>, Vec<(u32, u32, u32)>) {
    let home = homes(&a.files, &a.edges);
    let nf = a.files.len();
    let mut m: std::collections::BTreeMap<(u32, u32), u32> = Default::default();
    for e in a.edges.iter().filter(|e| (e.to as usize) < nf && !matches!(e.role, Role::Member | Role::Owner)) {
        if (e.from as usize) >= nf {
            continue;
        }
        let k = (home[e.from as usize], home[e.to as usize]);
        if k.0 != k.1 {
            *m.entry(k).or_default() += 1;
        }
    }
    let mut n: Vec<u32> = m.keys().flat_map(|k| [k.0, k.1]).collect();
    n.sort_unstable();
    n.dedup();
    (n, m.into_iter().map(|((x, y), c)| (x, y, c)).collect())
}

pub fn dot(a: &Analysis) -> String {
    let (n, e) = grouped(a);
    let mut o =
        String::from("digraph vines {\n  rankdir=LR;\n  node [shape=box, style=rounded, fontname=\"Segoe UI\"];\n");
    let q = |s: &str| s.replace('\\', "\\\\").replace('"', "\\\"");
    for i in n {
        let f = &a.files[i as usize];
        let s = if f.kind.is_lib() { ", style=\"rounded,filled\", fillcolor=\"#e6eefc\"" } else { "" };
        let _ = writeln!(o, "  n{i} [label=\"{}\"{s}];", q(f.name()));
    }
    for (x, y, c) in e {
        let _ = writeln!(o, "  n{x} -> n{y} [penwidth={:.1}];", 1.0 + (c as f32).ln());
    }
    o + "}\n"
}

pub fn mermaid(a: &Analysis) -> String {
    let (n, e) = grouped(a);
    let mut o = String::from("graph LR\n");
    for i in n {
        let f = &a.files[i as usize];
        let s = f.name().replace('"', "'");
        let _ = if f.kind.is_lib() { writeln!(o, "  n{i}[[\"{s}\"]]") } else { writeln!(o, "  n{i}[\"{s}\"]") };
    }
    for (x, y, _) in e {
        let _ = writeln!(o, "  n{x} --> n{y}");
    }
    o
}

pub fn csv(a: &Analysis) -> String {
    let mut o = String::from("from,relation,to,status\r\n");
    let q = |s: &str| {
        // Excel runs cells that start with these, so neutralise them.
        let s = if s.starts_with(['=', '+', '-', '@']) { format!("'{s}") } else { s.to_string() };
        if s.contains([',', '"', '\n']) {
            format!("\"{}\"", s.replace('"', "\"\""))
        } else {
            s
        }
    };
    for e in &a.edges {
        let t = &a.nodes[e.to as usize];
        let st = if e.moved { "moved" } else { t.kind.tag() };
        let _ = write!(o, "{},{},{},{st}\r\n", q(&a.nodes[e.from as usize].path), e.role.tag(), q(&t.path));
    }
    o
}
