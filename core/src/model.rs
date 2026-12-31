//! What one scanned file turns into.

use crate::path::LvPath;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Kind {
    Vi,
    Ctl,
    Vim,
    Template,
    Library,
    Class,
    XControl,
    XNode,
    Project,
    Packed,
    Dll,
    Exe,
    Sequence,
    Other,
}
impl Kind {
    pub fn from_ext(e: &str) -> Kind {
        match e {
            "vi" => Kind::Vi,
            "ctl" => Kind::Ctl,
            "vim" => Kind::Vim,
            "vit" | "ctt" => Kind::Template,
            "lvlib" => Kind::Library,
            "lvclass" => Kind::Class,
            "xctl" => Kind::XControl,
            "xnode" => Kind::XNode,
            "lvproj" => Kind::Project,
            "lvlibp" => Kind::Packed,
            "dll" | "ocx" => Kind::Dll,
            "exe" => Kind::Exe,
            "seq" => Kind::Sequence,
            _ => Kind::Other,
        }
    }
    pub fn tag(self) -> &'static str {
        match self {
            Kind::Vi => "vi",
            Kind::Ctl => "ctl",
            Kind::Vim => "vim",
            Kind::Template => "template",
            Kind::Library => "library",
            Kind::Class => "class",
            Kind::XControl => "xcontrol",
            Kind::XNode => "xnode",
            Kind::Project => "project",
            Kind::Packed => "packed",
            Kind::Dll => "dll",
            Kind::Exe => "exe",
            Kind::Sequence => "sequence",
            Kind::Other => "other",
        }
    }
    /// Files that hold a block diagram or front panel.
    pub fn is_vi(self) -> bool {
        matches!(self, Kind::Vi | Kind::Ctl | Kind::Vim | Kind::Template)
    }
    pub fn is_lib(self) -> bool {
        matches!(self, Kind::Library | Kind::Class | Kind::XControl | Kind::XNode)
    }
}

/// Why one file needs another.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Role {
    Call,
    TypeDef,
    Class,
    Parent,
    Member,
    Owner,
    Dll,
    Assembly,
    ActiveX,
    Variable,
    Resource,
    Launch,
}
impl Role {
    pub const ALL: [Role; 12] = [
        Role::Call,
        Role::TypeDef,
        Role::Class,
        Role::Parent,
        Role::Member,
        Role::Owner,
        Role::Dll,
        Role::Assembly,
        Role::ActiveX,
        Role::Variable,
        Role::Resource,
        Role::Launch,
    ];
    pub fn tag(self) -> &'static str {
        match self {
            Role::Call => "calls",
            Role::TypeDef => "uses type",
            Role::Class => "uses class",
            Role::Parent => "inherits",
            Role::Member => "contains",
            Role::Owner => "belongs to",
            Role::Dll => "calls DLL",
            Role::Assembly => "uses .NET",
            Role::ActiveX => "uses ActiveX",
            Role::Variable => "uses variable",
            Role::Resource => "uses file",
            Role::Launch => "launches",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Link {
    pub role: Role,
    /// Qualified name, outermost library first, e.g. `["Actor Framework.lvlib", "Actor.lvclass", "Do.vi"]`.
    pub name: Vec<String>,
    pub path: Option<LvPath>,
    /// Read from a VI that is stored inside this file. See [`crate::scan`].
    pub inner: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
pub struct Version {
    pub major: u8,
    pub minor: u8,
    pub fix: u8,
}
impl Version {
    /// LabVIEW packs versions as BCD major, then one nibble each for minor and fix.
    pub fn from_raw(v: u32) -> Option<Version> {
        let m = (v >> 24) as u8;
        let major = (m >> 4) * 10 + (m & 15);
        (major > 0).then_some(Version { major, minor: (v >> 20 & 15) as u8, fix: (v >> 16 & 15) as u8 })
    }
    /// "LabVIEW 2024" for 24.x, "LabVIEW 8.6" for the old numbering.
    pub fn product(self) -> String {
        match self.major {
            0..=8 => format!("LabVIEW {}.{}", self.major, self.minor),
            9 => "LabVIEW 2009".into(),
            m => format!("LabVIEW 20{m:02}"),
        }
    }
    /// Files saved by different updates of one yearly release open in all of them.
    pub fn release(self) -> (u8, u8) {
        if self.major <= 8 {
            (self.major, self.minor)
        } else if self.major == 10 {
            (10, 0)
        } else {
            (self.major, 0)
        }
    }
}

pub mod flag {
    pub const BROKEN: u32 = 1;
    pub const BREAKPOINT: u32 = 1 << 1;
    pub const RUN_ON_OPEN: u32 = 1 << 2;
    pub const REENTRANT: u32 = 1 << 3;
    pub const SHARED_CLONES: u32 = 1 << 4;
    pub const SUBROUTINE: u32 = 1 << 5;
    pub const INLINE: u32 = 1 << 6;
    pub const PASSWORD: u32 = 1 << 7;
    pub const NO_DIAGRAM: u32 = 1 << 8;
    pub const SOURCE_ONLY: u32 = 1 << 9;
    pub const POLYMORPHIC: u32 = 1 << 10;
    pub const X86: u32 = 1 << 11;
    pub const X64: u32 = 1 << 12;
    pub const DOTNET: u32 = 1 << 13;
    pub const DYNAMIC: u32 = 1 << 14;
    pub const NAMES: [(u32, &str); 15] = [
        (BROKEN, "saved broken"),
        (BREAKPOINT, "suspend when called"),
        (RUN_ON_OPEN, "runs when opened"),
        (REENTRANT, "reentrant"),
        (SHARED_CLONES, "shared clones"),
        (SUBROUTINE, "subroutine priority"),
        (INLINE, "inlined"),
        (PASSWORD, "password protected"),
        (NO_DIAGRAM, "no block diagram"),
        (SOURCE_ONLY, "compiled code separate"),
        (POLYMORPHIC, "polymorphic"),
        (X86, "32-bit"),
        (X64, "64-bit"),
        (DOTNET, ".NET"),
        (DYNAMIC, "dynamic dispatch"),
    ];
}

#[derive(Clone, Debug, Default)]
pub struct ProjectInfo {
    /// Everything LabVIEW itself listed under "Dependencies" when the project was saved.
    pub recorded: Vec<LvPath>,
    pub builds: Vec<(String, String)>,
    pub targets: Vec<(String, String)>,
}

#[derive(Clone, Debug)]
pub struct FileRec {
    /// Relative to the scanned folder, `/` separators.
    pub path: String,
    pub kind: Kind,
    pub size: u32,
    /// Release the file was saved for.
    pub version: Option<Version>,
    /// Exact build that saved it, such as `24.3.6`.
    pub saved_by: Option<String>,
    pub flags: u32,
    /// Libraries that own this file, outermost first.
    pub owner: Vec<String>,
    pub links: Vec<Link>,
    /// Class members that LabVIEW picks at run time, so no caller is recorded.
    pub overrides: Vec<String>,
    pub hash: u64,
    /// True when every link table was read to its declared end.
    pub complete: bool,
    pub icon: Option<Box<[u8; 1024]>>,
    pub project: Option<Box<ProjectInfo>>,
    pub error: Option<String>,
}
impl FileRec {
    pub fn new(path: String, size: usize) -> FileRec {
        let kind = Kind::from_ext(&crate::util::ext(&path));
        FileRec {
            path,
            kind,
            size: size.min(u32::MAX as usize) as u32,
            version: None,
            saved_by: None,
            flags: 0,
            owner: Vec::new(),
            links: Vec::new(),
            overrides: Vec::new(),
            hash: 0,
            complete: true,
            icon: None,
            project: None,
            error: None,
        }
    }
    pub fn name(&self) -> &str {
        crate::util::file_name(&self.path)
    }
    pub fn qualified(&self) -> String {
        let mut s = self.owner.join(":");
        if !s.is_empty() {
            s.push(':');
        }
        s + self.name()
    }
}
