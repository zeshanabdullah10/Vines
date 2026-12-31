//! Works out which package a path belongs to, using `packages.txt` plus any user rules.

use crate::util::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Source {
    Ni,
    Vipm,
    Other,
    /// Not in the table. The user still needs it, we just cannot name it.
    Unknown,
    LabVIEW,
}
impl Source {
    pub fn tag(self) -> &'static str {
        match self {
            Source::LabVIEW => "labview",
            Source::Ni => "ni",
            Source::Vipm => "vipm",
            Source::Other => "other",
            Source::Unknown => "unknown",
        }
    }
    pub fn how(self) -> &'static str {
        match self {
            Source::LabVIEW => "ships with LabVIEW",
            Source::Ni => "NI Package Manager",
            Source::Vipm => "VI Package Manager",
            Source::Other => "separate installer",
            Source::Unknown => "not recognised",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Package {
    pub source: Source,
    pub name: String,
    pub id: Option<String>,
}

struct Rule {
    key: String,
    wild: bool,
    pkg: Package,
}
pub struct Table {
    prefix: Vec<Rule>,
    suffix: Vec<Rule>,
    exact: Map<String, Package>,
}

impl Default for Table {
    fn default() -> Self {
        let mut t = Table { prefix: vec![], suffix: vec![], exact: Map::default() };
        t.add(include_str!("packages.txt")).expect("built-in package table");
        t
    }
}

impl Table {
    /// Adds rules. Later rules win over earlier ones of the same length.
    pub fn add(&mut self, src: &str) -> Result<(), String> {
        for (i, l) in src.lines().enumerate() {
            let l = l.trim();
            if l.is_empty() || l.starts_with('#') {
                continue;
            }
            let f: Vec<&str> = l.split('|').map(str::trim).collect();
            let err = |m: &str| format!("line {}: {m}", i + 1);
            if f.len() < 2 || f[0].is_empty() || f[1].is_empty() {
                return Err(err("expected `path prefix | name | source | id`"));
            }
            let source = match f.get(2).copied().unwrap_or("other") {
                "labview" => Source::LabVIEW,
                "ni" => Source::Ni,
                "vipm" => Source::Vipm,
                "other" | "" => Source::Other,
                x => return Err(err(&format!("unknown source `{x}`; use labview, ni, vipm or other"))),
            };
            let id = f.get(3).filter(|s| !s.is_empty()).map(|s| s.to_string());
            let pkg = Package { source, name: f[1].to_string(), id };
            let k = f[0].to_lowercase();
            match k.as_bytes()[0] {
                b'~' => self.suffix.push(Rule { key: k[1..].to_string(), wild: false, pkg }),
                b'=' | b'@' => {
                    self.exact.insert(k[1..].to_string(), pkg);
                }
                _ => {
                    let wild = k.ends_with('*');
                    let key = k.trim_end_matches('*').trim_end_matches('/').to_string();
                    self.prefix.push(Rule { key, wild, pkg });
                }
            }
        }
        // Longest first; the stable sort plus reverse keeps later rules ahead.
        self.prefix.reverse();
        self.prefix.sort_by_key(|r| std::cmp::Reverse(r.key.len()));
        Ok(())
    }

    /// `path` starts with a LabVIEW folder such as `<vilib>`.
    pub fn of_path(&self, path: &str) -> Package {
        let low = path.to_lowercase();
        for r in &self.prefix {
            let Some(rest) = low.strip_prefix(r.key.as_str()) else { continue };
            if !r.wild {
                if rest.is_empty() || rest.starts_with('/') {
                    return r.pkg.clone();
                }
                continue;
            }
            // Keep the original letter case of the folder that fills the star.
            let cut = path.len() - rest.len();
            let Some(tail) = path.get(cut..) else { continue };
            let part = tail.trim_start_matches('/').split('/').next().unwrap_or("");
            if part.is_empty() || (rest.starts_with('/') && !tail.trim_start_matches('/').contains('/')) {
                continue;
            }
            let part = part.trim_end_matches(".llb");
            return Package {
                source: r.pkg.source,
                name: r.pkg.name.replace('*', &title(part)),
                id: r.pkg.id.as_ref().map(|i| i.replace('*', part)),
            };
        }
        if let Some(p) = self.of_name(file_name(path)) {
            return p;
        }
        let mut c = path.split('/');
        let root = c.next().unwrap_or("");
        let mut part = c.next().unwrap_or("");
        if part.eq_ignore_ascii_case("addons") {
            part = c.next().unwrap_or(part);
        }
        let folder = match root {
            "<vilib>" => "vi.lib",
            "<userlib>" => "user.lib",
            "<instrlib>" => "instr.lib",
            // Menus, help, templates and so on only hold LabVIEW's own files.
            _ => return Package { source: Source::LabVIEW, name: "LabVIEW".into(), id: None },
        };
        Package { source: Source::Unknown, name: format!("{part} (in {folder})"), id: None }
    }
    pub fn of_name(&self, name: &str) -> Option<Package> {
        let low = name.to_lowercase();
        if let Some(p) = self.exact.get(&low) {
            return Some(p.clone());
        }
        let stem = low.rfind('.').map_or(low.as_str(), |i| &low[..i]);
        self.suffix.iter().rev().find(|r| stem.ends_with(&r.key)).map(|r| r.pkg.clone())
    }
}

fn title(s: &str) -> String {
    let mut c = s.chars();
    c.next().map_or(String::new(), |f| f.to_uppercase().collect::<String>() + c.as_str())
}

/// DLLs that are part of Windows itself.
pub fn windows_dll(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    if n.starts_with("api-ms-win-") || n.starts_with("ext-ms-") {
        return true;
    }
    const W: &str = " advapi32 avicap32 avrt bcrypt cfgmgr32 combase comctl32 comdlg32 credui crypt32 cryptbase cryptui d2d1 \
        d3d11 d3d12 d3d9 d3dcompiler_47 dbghelp dnsapi dsound dwmapi dwrite dxgi gdi32 gdiplus hid imagehlp imm32 \
        iphlpapi kernel32 kernelbase mpr mscoree msi msimg32 msvcrt mswsock ncrypt netapi32 normaliz ntdll odbc32 ole32 \
        oleacc oleaut32 opengl32 pdh powrprof psapi rasapi32 rpcrt4 secur32 sensapi setupapi shcore shfolder shell32 shlwapi \
        ucrtbase urlmon user32 userenv usp10 uxtheme version winhttp wininet winmm winscard winspool.drv wintrust \
        winusb wldap32 ws2_32 wsock32 wtsapi32 xinput1_4 ";
    let stem = n.strip_suffix(".dll").unwrap_or(&n);
    W.contains(&format!(" {stem} "))
}

/// DLLs in LabVIEW's own `resource` folder, which VIs load by name alone.
pub fn labview_dll(name: &str) -> bool {
    const L: &str = " domuserdefref headerparser labview libhttp logosbrw lvalarms lvanlys lvblas lvimptsl lvinput \
        lviosrg lvpalettesearch lvscenegraph lvsound2 lvstorage lvuste ni_httpclient ni_nwstreams ni_webdavlvclient \
        nicont nicontdt nicpulib nilvce niscanengineconfigintf nismtpclient nitaglv systemlogging varprop \
        varpropdlg webserviceutils ws_runtime ";
    let n = name.to_ascii_lowercase();
    n.strip_suffix(".dll").is_some_and(|s| L.contains(&format!(" {s} ")))
}

/// Files that are installed with TestStand and turn up in most sequences.
pub fn teststand_file(path: &str) -> bool {
    let low = path.to_lowercase();
    if low.starts_with("components/models/modelplugins/ni_") || low.starts_with("tools/profiler/") {
        return true;
    }
    let name = low.rsplit('/').next().unwrap_or("");
    const T: [&str; 19] = [
        "batchmodel.seq",
        "callcvicodemodule.dll",
        "callexec.dll",
        "commonsubsteps.dll",
        "defaultmodel.seq",
        "ioconfigurationframework.dll",
        "modelsupport2.dll",
        "msgbox.dll",
        "ni_csv.dll",
        "ni_simpletextreport_cvi.dll",
        "ni_simpletextreport_dotnet.dll",
        "niflowcontrol.dll",
        "nisteptypecontrols.dll",
        "parallelmodel.seq",
        "propertyloader.dll",
        "sequentialmodel.seq",
        "syncsteps.dll",
        "tsdbcomponents.dll",
        "tsdotnetsupport.dll",
    ];
    T.contains(&name)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rules() {
        let t = Table::default();
        let p = t.of_path("<userlib>/_OpenG.lib/file/file.llb/Build Path__ogtk.vi");
        assert_eq!((p.name.as_str(), p.id.as_deref()), ("OpenG File", Some("oglib_file")));
        assert_eq!(t.of_path("<vilib>/Utility/error.llb/Clear Errors.vi").source, Source::LabVIEW);
        assert_eq!(t.of_path("<vilib>/UtilityX/a.vi").source, Source::Unknown);
        assert_eq!(t.of_path("<vilib>/addons/_JKI Toolkits/VI Tester/x.vi").name, "JKI VI Tester");
        assert_eq!(t.of_path("<vilib>/Acme/Motor/x.vi").name, "Acme (in vi.lib)");
        assert_eq!(t.of_name("VISA64.dll").unwrap().name, "NI-VISA");
        assert!(labview_dll("lvanlys.dll") && !labview_dll("lvmine.dll"));
        assert!(windows_dll("KERNEL32.dll") && !windows_dll("motor.dll"));
    }
}
