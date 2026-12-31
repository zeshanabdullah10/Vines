//! `vines-cli check`: project rules for CI, read from a small text file.

use vines_core::analyze::*;
use vines_core::pkg::Source;
use vines_core::util::Set;

pub struct Rules {
    fail: Vec<String>,
    max: Option<u16>,
    allow: Vec<String>,
    deny: Vec<(String, String)>,
}

pub const EXAMPLE: &str = "\
# Rules for `vines-cli check`. Exit code 1 means a rule was broken.

# Findings that fail the build. `errors` means every error.
fail = errors, breakpoint, library-cycle

# Newest LabVIEW a file may be saved in.
max-labview = 2024

# Only these add-ons may be used. `*` matches anything.
# allow-package = OpenG *, DQMH Framework, NI-DAQmx

# Architecture rules. `**` crosses folders.
# deny = Drivers/** -> Modules/**
";

/// `*` stays inside one folder, `**` crosses folders. Ignores case.
pub fn glob(p: &str, s: &str) -> bool {
    fn go(p: &[u8], s: &[u8]) -> bool {
        match p {
            [] => s.is_empty(),
            [b'*', b'*', b'/', r @ ..] => go(r, s) || (0..s.len()).any(|i| s[i] == b'/' && go(r, &s[i + 1..])),
            [b'*', b'*', r @ ..] => (0..=s.len()).any(|i| go(r, &s[i..])),
            [b'*', r @ ..] => {
                let n = s.iter().position(|&c| c == b'/').unwrap_or(s.len());
                (0..=n).any(|i| go(r, &s[i..]))
            }
            [b'?', r @ ..] => s.first().is_some_and(|&c| c != b'/') && go(r, &s[1..]),
            [c, r @ ..] => s.first() == Some(c) && go(r, &s[1..]),
        }
    }
    go(p.to_lowercase().as_bytes(), s.to_lowercase().as_bytes())
}

impl Rules {
    pub fn parse(src: &str) -> Result<Rules, String> {
        let mut r = Rules { fail: vec![], max: None, allow: vec![], deny: vec![] };
        let mut any = false;
        for (i, l) in src.lines().enumerate() {
            let l = if l.trim_start().starts_with('#') { "" } else { l.split(" #").next().unwrap_or("").trim() };
            if l.is_empty() {
                continue;
            }
            let at = |m: String| format!("rules line {}: {m}", i + 1);
            let (k, v) = l.split_once('=').ok_or_else(|| at("expected `name = value`".into()))?;
            let list = || v.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
            any = true;
            match k.trim() {
                "fail" => r.fail.extend(list()),
                "allow-package" => r.allow.extend(list()),
                "max-labview" => {
                    r.max = Some(v.trim().parse().map_err(|_| at(format!("`{}` is not a year", v.trim())))?)
                }
                "deny" => {
                    let (a, b) = v.split_once("->").ok_or_else(|| at("expected `from -> to`".into()))?;
                    r.deny.push((a.trim().into(), b.trim().into()));
                }
                x => return Err(at(format!("unknown rule `{x}`"))),
            }
        }
        if !any {
            r.fail.push("errors".into());
        }
        Ok(r)
    }

    /// Broken rules as `(code, path, message)`.
    pub fn run(&self, a: &Analysis) -> Vec<(String, String, String)> {
        let mut out = Vec::new();
        for f in &a.findings {
            let hit = self.fail.iter().any(|x| x == f.code || (x == "errors" && f.severity == Severity::Error));
            if hit {
                for &n in &f.nodes {
                    out.push((f.code.to_string(), a.nodes[n as usize].path.clone(), f.fix.to_string()));
                }
            }
        }
        if let Some(m) = self.max {
            for f in &a.files {
                if let Some(v) = f.version {
                    let y = if v.major >= 9 { 2000 + v.major as u16 } else { 0 };
                    if y > m {
                        out.push((
                            "max-labview".into(),
                            f.path.clone(),
                            format!("Saved in {}, the limit is {m}.", v.product()),
                        ));
                    }
                }
            }
        }
        if !self.allow.is_empty() {
            for (n, p) in a.to_install() {
                if p.source != Source::LabVIEW && !self.allow.iter().any(|g| glob(g, &p.name)) {
                    for &u in &n.users {
                        out.push((
                            "allow-package".into(),
                            a.nodes[u as usize].path.clone(),
                            format!("Uses {}, which is not on the allowed list.", p.name),
                        ));
                    }
                }
            }
        }
        let mut seen = Set::default();
        for (from, to) in &self.deny {
            for e in &a.edges {
                let (x, y) = (&a.nodes[e.from as usize].path, &a.nodes[e.to as usize].path);
                if glob(from, x) && glob(to, y) && seen.insert((e.from, e.to)) {
                    out.push(("deny".into(), x.clone(), format!("Must not use {y} (rule `{from} -> {to}`).")));
                }
            }
        }
        out.sort();
        out.dedup();
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn globs() {
        assert!(glob("Drivers/**", "drivers/Serial/Write.vi"));
        assert!(glob("**/*.ctl", "a/b/c.ctl") && glob("**/*.ctl", "c.ctl"));
        assert!(!glob("Drivers/*", "Drivers/Serial/Write.vi"));
        assert!(glob("OpenG *", "OpenG File") && !glob("OpenG *", "OpenG"));
    }
    #[test]
    fn rejects_typos() {
        assert!(Rules::parse("fial = errors").is_err());
        assert!(Rules::parse("max-labview = new").is_err());
        assert!(Rules::parse(EXAMPLE).is_ok());
    }
}
