//! Builds a made-up LabVIEW project, byte by byte, in the real file formats.
//!
//! The web demo and the tests both run on this, so the repository does not need to carry
//! anyone else's VIs. The files contain links, flags and icons but no runnable code.

/// One 32 x 32 icon: a coloured banner, a frame and a few glyph pixels.
fn icon(seed: &str, colour: u8) -> [u8; 1024] {
    const BLACK: u8 = 255;
    let mut p = [0u8; 1024];
    let mut h = seed.bytes().fold(7u32, |a, b| a.wrapping_mul(31).wrapping_add(b as u32));
    for y in 0..32usize {
        for x in 0..32usize {
            let edge = x == 0 || y == 0 || x == 31 || y == 31;
            p[y * 32 + x] = if edge || y == 9 {
                BLACK
            } else if y < 9 {
                colour
            } else {
                0
            };
        }
    }
    for x in (3..28).step_by(4) {
        h = h.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        for y in 3..7 {
            if h >> (y + 8) & 1 == 1 {
                p[y * 32 + x] = BLACK;
                p[y * 32 + x + 1] = BLACK;
            }
        }
    }
    // Mirrored glyph, so every icon looks deliberate.
    for y in 0..7usize {
        h = h.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        for x in 0..4usize {
            if h >> (x + 12) & 1 == 1 {
                for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                    for cx in [8 + x * 2, 22 - x * 2] {
                        p[(13 + y * 2 + dy) * 32 + cx + dx] = colour;
                    }
                }
            }
        }
    }
    p
}

fn be(o: &mut Vec<u8>, v: u32) {
    o.extend(v.to_be_bytes());
}
fn ps(o: &mut Vec<u8>, s: &str) {
    o.push(s.len() as u8);
    o.extend(s.bytes());
}

/// `PTH0`. Accepts `<vilib>/..`, `../..` (relative) or `C:/..`.
fn pth(o: &mut Vec<u8>, p: &str) {
    let (rel, comps): (u16, Vec<String>) = if p.starts_with('<') {
        (0, p.split('/').map(String::from).collect())
    } else if let Some((d, r)) = p.split_once(":/") {
        (0, std::iter::once(d.to_string()).chain(r.split('/').map(String::from)).collect())
    } else if !p.contains('/') && p.to_lowercase().ends_with(".dll") {
        (0, vec![p.to_string()])
    } else {
        let mut c = vec![String::new()];
        let mut r = p;
        while let Some(x) = r.strip_prefix("../") {
            c.push(String::new());
            r = x;
        }
        c.extend(r.split('/').map(String::from));
        (1, c)
    };
    let body: usize = comps.iter().map(|c| c.len() + 1).sum();
    o.extend(b"PTH0");
    be(o, body as u32 + 4);
    o.extend(rel.to_be_bytes());
    o.extend((comps.len() as u16).to_be_bytes());
    for c in &comps {
        ps(o, c);
    }
}

/// One link table with its declared record count.
fn table(tag: &[u8; 4], l: &[(&[u8; 4], Vec<&str>, &str)]) -> Vec<u8> {
    let mut o = vec![0, 1];
    o.extend(tag);
    be(&mut o, l.len() as u32);
    for (id, names, path) in l {
        o.extend([0, 2]);
        o.extend(*id);
        while o.len() % 4 != 0 {
            o.push(0);
        }
        be(&mut o, names.len() as u32);
        for n in names {
            ps(&mut o, n);
        }
        if o.len() % 2 != 0 {
            o.push(0);
        }
        pth(&mut o, path);
        be(&mut o, 0);
    }
    o.extend([0, 3]);
    o
}

fn container(kind: &[u8; 4], blocks: &[(&[u8; 4], Vec<u8>)]) -> Vec<u8> {
    let mut data = Vec::new();
    let mut at = Vec::new();
    for (_, b) in blocks {
        at.push(data.len() as u32);
        be(&mut data, b.len() as u32);
        data.extend(b);
        while data.len() % 4 != 0 {
            data.push(0);
        }
    }
    let info = 32 + data.len() as u32;
    let mut head = b"RSRC\r\n\0\x03".to_vec();
    head.extend(kind);
    head.extend(b"LBVW");
    let n = blocks.len() as u32;
    let list = 52u32;
    let len = list + 4 + n * 12 + n * 20;
    for v in [info, len, 32, data.len() as u32] {
        be(&mut head, v);
    }
    let mut out = head.clone();
    out.extend(&data);
    out.extend(&head);
    for v in [0, 0, 32, list, len] {
        be(&mut out, v);
    }
    be(&mut out, n - 1);
    for (i, (id, _)) in blocks.iter().enumerate() {
        out.extend(*id);
        be(&mut out, 0);
        be(&mut out, 4 + n * 12 + i as u32 * 20);
    }
    for a in at {
        for v in [0, u32::MAX, 0, a, 0] {
            be(&mut out, v);
        }
    }
    out
}

#[derive(Default)]
pub struct Vi<'a> {
    pub year: u8,
    pub build: &'a str,
    pub flags: u32,
    pub lib: Option<(&'a str, &'a str)>,
    pub calls: Vec<&'a str>,
    /// A whole VI kept inside this one, as LabVIEW does for malleable and Express VIs.
    pub inside: Option<Vec<u8>>,
    pub colour: u8,
}

pub fn vi(name: &str, v: &Vi) -> Vec<u8> {
    let ver = ((v.year / 10) as u32) << 28 | ((v.year % 10) as u32) << 24 | 0x8000;
    let mut sr = Vec::new();
    be(&mut sr, ver);
    be(&mut sr, v.flags);
    be(&mut sr, 1 << 10);
    sr.resize(160, 0);
    let mut vers = ver.to_be_bytes().to_vec();
    vers.extend([0, 0]);
    ps(&mut vers, v.build);
    vers.push(0);
    let ctl = name.ends_with(".ctl");
    let mut li: Vec<(&[u8; 4], Vec<&str>, &str)> = Vec::new();
    let mut bd: Vec<(&[u8; 4], Vec<&str>, &str)> = Vec::new();
    if let Some((_, p)) = v.lib {
        li.push((b"VILB", vec![], p));
    }
    for c in &v.calls {
        let f = c.rsplit('/').next().unwrap_or(c);
        let low = f.to_lowercase();
        // `lib!path` gives the qualified name of a library member.
        let (lib, path) = c.split_once('!').map_or((None, *c), |(l, p)| (Some(l), p));
        let mut q: Vec<&str> = lib.into_iter().collect();
        q.push(path.rsplit('/').next().unwrap_or(path));
        let (a, b): (&[u8; 4], &[u8; 4]) = if low.ends_with(".ctl") {
            (b"VICC", b"TDCC")
        } else if low.ends_with(".dll") {
            bd.push((b"NEXF", q, path));
            continue;
        } else if low.ends_with(".lvclass") {
            (b"VIPI", b"TCPI")
        } else {
            (b"VIVI", b"IUVI")
        };
        li.push((a, q.clone(), path));
        bd.push((b, q, path));
    }
    let mut blocks: Vec<(&[u8; 4], Vec<u8>)> = vec![
        (b"LVSR", sr),
        (b"vers", vers),
        (b"icl8", icon(name, v.colour).to_vec()),
        (b"LIvi", table(b"LVIN", &li)),
        (b"FPHb", vec![0; 4]),
    ];
    if !bd.is_empty() {
        blocks.push((b"LIbd", table(b"BDHP", &bd)));
    }
    if !ctl {
        blocks.push((b"BDHb", vec![0; 4]));
    }
    if let Some(i) = &v.inside {
        let mut b = vec![0; 8];
        b.extend(i);
        blocks.push((b"VINS", b));
    }
    if let Some((l, _)) = v.lib {
        let mut b = Vec::new();
        be(&mut b, 1);
        ps(&mut b, l);
        blocks.push((b"LIBN", b));
    }
    container(if ctl { b"LVCC" } else { b"LVIN" }, &blocks)
}

/// Packs files into one `.llb`.
pub fn llb(files: &[(&str, Vec<u8>)]) -> Vec<u8> {
    let mut dir = vec![0; 4];
    dir.extend(b"adir");
    for v in [2, 0, 0, files.len() as u32] {
        be(&mut dir, v);
    }
    let mut out: Vec<(&[u8; 4], Vec<u8>)> = Vec::new();
    for (i, (n, _)) in files.iter().enumerate() {
        be(&mut dir, i as u32);
        dir.extend(b"LVIN");
        dir.extend([0; 24]);
        ps(&mut dir, n);
        while dir.len() % 4 != 0 {
            dir.push(0);
        }
    }
    out.push((b"ADir", dir));
    // The container writer gives each block one section numbered 0, so one member only.
    if let Some((_, b)) = files.first() {
        out.push((b"UCRF", b.clone()));
    }
    container(b"LVAR", &out)
}

/// A DLL header with no code: enough to show its bitness and imports.
fn dll(x64: bool, imports: &[&str]) -> Vec<u8> {
    let mut d = vec![0u8; 0x400];
    let put = |d: &mut Vec<u8>, o: usize, b: &[u8]| d[o..o + b.len()].copy_from_slice(b);
    put(&mut d, 0, b"MZ");
    put(&mut d, 0x3c, &0x80u32.to_le_bytes());
    put(&mut d, 0x80, b"PE\0\0");
    put(&mut d, 0x84, &(if x64 { 0x8664u16 } else { 0x14c }).to_le_bytes());
    put(&mut d, 0x86, &1u16.to_le_bytes());
    let osz: u16 = if x64 { 240 } else { 224 };
    put(&mut d, 0x94, &osz.to_le_bytes());
    put(&mut d, 0x98, &(if x64 { 0x20bu16 } else { 0x10b }).to_le_bytes());
    let dirs = 0x98 + if x64 { 112 } else { 96 };
    put(&mut d, dirs + 8, &0x1000u32.to_le_bytes());
    let s = 0x98 + osz as usize;
    for (o, v) in [(8, 0x200u32), (12, 0x1000), (16, 0x200), (20, 0x200)] {
        put(&mut d, s + o, &v.to_le_bytes());
    }
    let mut n = 0x100;
    for (i, name) in imports.iter().enumerate() {
        put(&mut d, 0x200 + i * 20 + 12, &(0x1000 + n as u32).to_le_bytes());
        put(&mut d, 0x200 + n, name.as_bytes());
        n += name.len() + 1;
    }
    d
}

pub fn library(kind: &str, year: u8, parent: Option<&str>, items: &[&str]) -> Vec<u8> {
    let mut s = format!("<?xml version='1.0' encoding='UTF-8'?>\n<{kind} LVVersion=\"{year}008000\">\n");
    s += "\t<Property Name=\"NI.LV.All.SourceOnly\" Type=\"Bool\">true</Property>\n";
    if let Some(p) = parent {
        let n = p.rsplit('/').next().unwrap_or(p);
        s += &format!("\t<Item Name=\"{n}\" Type=\"Parent\" URL=\"{p}\"/>\n");
    }
    for i in items {
        let n = i.rsplit('/').next().unwrap_or(i);
        let over = if parent.is_some() { "false" } else { "true" };
        s += &format!("\t<Item Name=\"{n}\" Type=\"VI\" URL=\"{i}\">\n\t\t<Property Name=\"NI.ClassItem.IsStaticMethod\" Type=\"Bool\">{over}</Property>\n\t</Item>\n");
    }
    (s + &format!("</{kind}>\n")).into_bytes()
}

/// `(path, bytes)` for every file of the demo project.
pub fn project() -> Vec<(String, Vec<u8>)> {
    // Palette indexes: blue, green, orange, purple, red, teal.
    const BLUE: u8 = 0x98;
    const GREEN: u8 = 0x78;
    const ORANGE: u8 = 11;
    const PURPLE: u8 = 0x5e;
    const RED: u8 = 35;
    const TEAL: u8 = 0x9f;
    const ERR: &str = "<vilib>/Utility/error.llb/Clear Errors.vi";
    const SEH: &str = "<vilib>/Utility/error.llb/Simple Error Handler.vi";
    const ADMIN: &str = "<vilib>/Delacor/Delacor QMH/Libraries/Module Admin_class/Delacor_lib_QMH_Module Admin.lvclass";
    const DAQ: &str = "<vilib>/DAQmx/read.llb/DAQmx Read (Analog 1D Wfm NChan NSamp).vi";
    const DAQS: &str = "<vilib>/DAQmx/create/channels.llb/DAQmx Create Channel (AI-Voltage-Basic).vi";
    const VISA: &str = "<vilib>/Instr/_visa.llb/VISA Configure Serial Port (Instr).vi";
    let mut out: Vec<(String, Vec<u8>)> = Vec::new();
    let mut put = |p: &str, b: Vec<u8>| out.push((p.to_string(), b));

    struct M {
        dir: &'static str,
        lib: &'static str,
        colour: u8,
        vis: &'static [(&'static str, &'static [&'static str])],
    }
    let modules = [
        M {
            dir: "Modules/Motor",
            lib: "Motor.lvlib",
            colour: BLUE,
            vis: &[
                ("Motor Main.vi", &["Start Motor.vi", "Stop Motor.vi", "Read Speed.vi", "Handle Exit.vi", ADMIN, SEH]),
                ("Start Motor.vi", &["Motor State.ctl", "Send Command.vi", ERR]),
                ("Stop Motor.vi", &["Motor State.ctl", "Send Command.vi"]),
                ("Read Speed.vi", &["Send Command.vi", "../../Shared/Filter Signal.vi", "../../Drivers/motor.dll"]),
                (
                    "Send Command.vi",
                    &["../../Drivers/Serial/Serial Write.vi", "../../Drivers/Serial/Serial Read.vi", "Motor State.ctl"],
                ),
                ("Handle Exit.vi", &["Stop Motor.vi", ADMIN]),
                // Closes the loop between Motor and Logger.
                ("Log Speed.vi", &["Logger.lvlib!../Logger/Log Value.vi", "Read Speed.vi"]),
                ("Motor State.ctl", &[]),
            ],
        },
        M {
            dir: "Modules/Logger",
            lib: "Logger.lvlib",
            colour: GREEN,
            vis: &[
                ("Logger Main.vi", &["Open Log.vi", "Log Value.vi", "Close Log.vi", ADMIN, SEH]),
                (
                    "Open Log.vi",
                    &[
                        "Log Settings.ctl",
                        "<userlib>/_OpenG.lib/file/file.llb/Build Path__ogtk.vi",
                        "<userlib>/_OpenG.lib/file/file.llb/Create Dir if Non-Existant__ogtk.vi",
                    ],
                ),
                (
                    "Log Value.vi",
                    &[
                        "Log Settings.ctl",
                        "<userlib>/_OpenG.lib/string/string.llb/Trim Whitespace__ogtk.vi",
                        "Motor.lvlib!../Motor/Motor State.ctl",
                    ],
                ),
                ("Close Log.vi", &["Log Settings.ctl", ERR]),
                ("Log Settings.ctl", &[]),
            ],
        },
        M {
            dir: "Modules/Acquisition",
            lib: "Acquisition.lvlib",
            colour: ORANGE,
            vis: &[
                (
                    "Acquisition Main.vi",
                    &["Configure Channels.vi", "Read Samples.vi", ADMIN, "Logger.lvlib!../Logger/Log Value.vi"],
                ),
                ("Configure Channels.vi", &["Channel List.ctl", DAQS]),
                (
                    "Read Samples.vi",
                    &["Channel List.ctl", DAQ, "../../Shared/Filter Signal.vi", "../../Shared/Scale Data.vi"],
                ),
                ("Channel List.ctl", &[]),
            ],
        },
    ];
    for m in &modules {
        for (n, calls) in m.vis {
            let flags = match *n {
                "Read Samples.vi" => 1 << 12,
                "Send Command.vi" => 1 << 5,
                _ => 0,
            };
            // Two files were saved in a newer LabVIEW than the rest.
            let (year, build) = if n.ends_with("Speed.vi") { (24, "24.3.2") } else { (20, "20.0.1") };
            let calls = calls.iter().copied().collect();
            let v = Vi { year, build, flags, lib: Some((m.lib, m.lib)), calls, colour: m.colour, inside: None };
            put(&format!("{}/{n}", m.dir), vi(n, &v));
        }
        let items: Vec<String> = m.vis.iter().map(|x| format!("../{}", x.0)).collect();
        let items: Vec<&str> = items.iter().map(String::as_str).collect();
        put(&format!("{}/{}", m.dir, m.lib), library("Library", 20, None, &items));
    }
    let plain =
        |calls: Vec<&'static str>, colour| Vi { year: 20, build: "20.0.1", calls, colour, ..Default::default() };
    put(
        "Main.vi",
        vi(
            "Main.vi",
            &plain(
                vec![
                    "Motor.lvlib!Modules/Motor/Motor Main.vi",
                    "Logger.lvlib!Modules/Logger/Logger Main.vi",
                    "Acquisition.lvlib!Modules/Acquisition/Acquisition Main.vi",
                    "Tests/Run Sequence.vi",
                    "Shared/Load Config.vi",
                    "Shared/Show Status.vi",
                    SEH,
                ],
                RED,
            ),
        ),
    );
    for (p, calls, c) in [
        (
            "Shared/Load Config.vi",
            vec![
                "Config.ctl",
                "<vilib>/Utility/config.llb/Config Data Open.vi",
                "<vilib>/addons/JSON API/JSON Value/Flatten to JSON.vi",
            ],
            TEAL,
        ),
        ("Shared/Show Status.vi", vec!["Config.ctl", ERR], TEAL),
        ("Shared/Filter Signal.vi", vec!["<vilib>/Analysis/3filter.llb/Butterworth Filter.vi"], TEAL),
        ("Shared/Old Filter.vi", vec!["<vilib>/Analysis/3filter.llb/Butterworth Filter.vi", "Config.ctl"], TEAL),
        ("Shared/Config.ctl", vec![], TEAL),
        ("Drivers/Serial/Serial Write.vi", vec!["../Port.ctl", VISA], PURPLE),
        (
            "Drivers/Serial/Serial Read.vi",
            vec!["../Port.ctl", VISA, "C:/Users/Ahmed/Desktop/tools/Parse Reply.vi"],
            PURPLE,
        ),
        ("Drivers/Port.ctl", vec![], PURPLE),
        (
            "Tests/Run Sequence.vi",
            vec![
                "Vibration Test/Vibration Test.lvclass",
                "Speed Test/Speed Test.lvclass",
                "Test/Execute.vi",
                "Report/Write Report.vi",
            ],
            RED,
        ),
        (
            "Tests/Report/Write Report.vi",
            vec![
                "<vilib>/addons/_office/_wordsup.llb/Word Add Document.vi",
                "../../Shared/Load Config.vi",
                "<vilib>/Acme/Report Style.vi",
            ],
            RED,
        ),
    ] {
        put(p, vi(crate::util::file_name(p), &plain(calls, c)));
    }
    // A small class tree with overrides.
    for (n, parent, calls) in [
        ("Test", None, vec!["../../Shared/Load Config.vi"]),
        (
            "Speed Test",
            Some("../../Test/Test.lvclass"),
            vec!["Motor.lvlib!../../Modules/Motor/Read Speed.vi", "../Limits.ctl"],
        ),
        (
            "Vibration Test",
            Some("../../Test/Test.lvclass"),
            vec!["Acquisition.lvlib!../../Modules/Acquisition/Read Samples.vi", "../Limits.ctl"],
        ),
    ] {
        let cls = format!("{n}.lvclass");
        let v = Vi { year: 20, build: "20.0.1", flags: 0, lib: Some((&cls, &cls)), calls, colour: RED, inside: None };
        put(&format!("Tests/{n}/Execute.vi"), vi("Execute.vi", &v));
        put(&format!("Tests/{n}/{cls}"), library("LVClass", 20, parent, &["../Execute.vi"]));
    }
    put("Tests/Limits.ctl", vi("Limits.ctl", &plain(vec![], RED)));
    put("Drivers/motor.dll", dll(false, &["KERNEL32.dll", "MSVCR120.dll"]));
    let mut p =
        String::from("<?xml version='1.0' encoding='UTF-8'?>\n<Project Type=\"Project\" LVVersion=\"20008000\">\n");
    p += "\t<Property Name=\"NI.LV.All.SourceOnly\" Type=\"Bool\">true</Property>\n\t<Item Name=\"My Computer\" Type=\"My Computer\">\n";
    for (n, t, u) in [
        ("Main.vi", "VI", "../Main.vi"),
        ("Motor.lvlib", "Library", "../Modules/Motor/Motor.lvlib"),
        ("Logger.lvlib", "Library", "../Modules/Logger/Logger.lvlib"),
        ("Acquisition.lvlib", "Library", "../Modules/Acquisition/Acquisition.lvlib"),
        ("Test.lvclass", "LVClass", "../Tests/Test/Test.lvclass"),
        ("Speed Test.lvclass", "LVClass", "../Tests/Speed Test/Speed Test.lvclass"),
        ("Vibration Test.lvclass", "LVClass", "../Tests/Vibration Test/Vibration Test.lvclass"),
    ] {
        p += &format!("\t\t<Item Name=\"{n}\" Type=\"{t}\" URL=\"{u}\"/>\n");
    }
    p += "\t\t<Item Name=\"Dependencies\" Type=\"Dependencies\"/>\n\t\t<Item Name=\"Build Specifications\" Type=\"Build\">\n\t\t\t<Item Name=\"Motor Test Bench\" Type=\"EXE\"/>\n\t\t</Item>\n\t</Item>\n</Project>\n";
    put("Motor Test Bench.lvproj", p.into_bytes());
    out
}

pub fn records() -> Vec<crate::model::FileRec> {
    project().iter().flat_map(|(p, b)| crate::scan::scan(p, b)).collect()
}
