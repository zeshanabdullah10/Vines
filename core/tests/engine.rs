use vines_core::analyze::*;
use vines_core::{archive, demo, report, scan};

fn demo_analysis() -> Analysis {
    analyze(demo::records(), Options::default())
}
fn names(a: &Analysis, code: &str) -> Vec<String> {
    let f = a.findings.iter().find(|f| f.code == code).unwrap_or_else(|| panic!("no {code} finding"));
    f.nodes.iter().map(|&n| a.nodes[n as usize].name.clone()).collect()
}

#[test]
fn every_demo_file_is_read_completely() {
    for f in demo::records() {
        assert!(f.complete && f.error.is_none(), "{}: {:?}", f.path, f.error);
    }
}
#[test]
fn finds_what_is_wrong_with_the_demo() {
    let a = demo_analysis();
    assert_eq!(names(&a, "missing-file"), ["Parse Reply.vi", "Scale Data.vi"]);
    assert_eq!(names(&a, "library-cycle"), ["Logger.lvlib", "Motor.lvlib"]);
    assert_eq!(names(&a, "newer-version"), ["Log Speed.vi", "Read Speed.vi"]);
    assert_eq!(names(&a, "breakpoint"), ["Read Samples.vi"]);
    assert_eq!(names(&a, "unused"), ["Log Speed.vi", "Old Filter.vi"]);
    assert_eq!(names(&a, "needs-32-bit"), ["motor.dll"]);
    assert_eq!(a.minimum.unwrap().product(), "LabVIEW 2024");
    assert!(!report::verdict(&a).0);
}
#[test]
fn names_the_packages() {
    let a = demo_analysis();
    let p: Vec<&str> = a.to_install().map(|x| x.1.name.as_str()).collect();
    for want in ["NI-DAQmx", "DQMH Framework", "OpenG File", "LAVA JSON API", "Visual C++ 2013 Redistributable"] {
        assert!(p.contains(&want), "{want} not in {p:?}");
    }
}
#[test]
fn explains_the_chain_to_a_missing_file() {
    let a = demo_analysis();
    let p = a.load.path(a.find("Main.vi")[0], a.find("Parse Reply.vi")[0]).unwrap();
    let n: Vec<&str> = p.iter().map(|&i| a.nodes[i as usize].name.as_str()).collect();
    assert_eq!(n, ["Main.vi", "Motor Main.vi", "Read Speed.vi", "Send Command.vi", "Serial Read.vi", "Parse Reply.vi"]);
}
#[test]
fn moved_files_are_found_by_name() {
    let mut r = demo::records();
    for f in r.iter_mut().filter(|f| f.path == "Shared/Filter Signal.vi") {
        f.path = "Elsewhere/Filter Signal.vi".into();
    }
    let a = analyze(r, Options::default());
    assert_eq!(names(&a, "moved-file"), ["Filter Signal.vi"]);
    assert_eq!(names(&a, "missing-file").len(), 2, "moved is not missing");
}
#[test]
fn paths_ignore_case() {
    let mut r = demo::records();
    r.iter_mut().for_each(|f| f.path = f.path.to_uppercase());
    assert_eq!(names(&analyze(r, Options::default()), "missing-file").len(), 2);
}
#[test]
fn same_name_different_content_is_a_conflict() {
    let mut r = demo::records();
    let v = demo::Vi { year: 20, build: "20.0.1", calls: vec!["Config.ctl"], colour: 9, ..Default::default() };
    r.extend(scan::scan("Copy/Main.vi", &demo::vi("Main.vi", &v)));
    assert_eq!(names(&analyze(r, Options::default()), "name-conflict").len(), 2);
}
#[test]
fn packed_libraries_act_like_folders() {
    let inner = demo::vi("Inside.vi", &demo::Vi { year: 20, build: "20.0.1", ..Default::default() });
    let mut r = scan::scan("lib/Tools.llb", &demo::llb(&[("Inside.vi", inner)]));
    assert_eq!(r[0].path, "lib/Tools.llb/Inside.vi");
    let v = demo::Vi { year: 20, build: "20.0.1", calls: vec!["lib/Tools.llb/Inside.vi"], ..Default::default() };
    r.extend(scan::scan("Top.vi", &demo::vi("Top.vi", &v)));
    let a = analyze(r, Options::default());
    assert!(a.findings.iter().all(|f| f.code != "missing-file"));
}
#[test]
fn git_lfs_pointers_are_called_out() {
    let r = scan::scan("a.vi", b"version https://git-lfs.github.com/spec/v1\noid sha256:0\nsize 1\n");
    assert!(r[0].error.is_some());
    assert_eq!(names(&analyze(r, Options::default()), "unreadable"), ["a.vi"]);
}
#[test]
fn sequence_files_count_as_callers() {
    let seq = br#"<?TS version="1"?><x><value>Tools\Old Filter.vi</value><value>..\Main.vi</value></x>"#;
    let r = scan::scan("Seq/Test.seq", seq);
    let l: Vec<String> = r[0].links.iter().map(|l| l.path.as_ref().unwrap().show()).collect();
    assert_eq!(l, ["<teststand>/TestStand", "Tools/Old Filter.vi", "../Main.vi"]);
}
/// A binary sequence file with these properties: (typed in for a step, name, value).
fn binary_seq(props: &[(bool, &str, &str)]) -> Vec<u8> {
    let mut tree = vec![0u8; 24];
    let mut strings = b"SequenceFileData\0".to_vec();
    let mut n = 1u32;
    for (typed, name, value) in props {
        if *typed {
            tree.extend([2, 0, 0, 0, 0, 0, 0, 0, 255, 255, 255, 255]);
        } else {
            tree.extend([0, 0, 0, 0, 0, 0, 0, 0, 11, 0, 0, 0]);
        }
        tree.extend(n.to_le_bytes());
        tree.extend((n + 1).to_le_bytes());
        tree.push(0); // properties are not aligned
        for s in [name, value] {
            strings.extend(s.as_bytes());
            strings.push(0);
        }
        n += 2;
    }
    tree.extend(n.to_le_bytes());
    tree.extend(strings);
    seq_file(&tree)
}
fn seq_file(tree: &[u8]) -> Vec<u8> {
    let mut d = vec![0u8; 1296];
    d[..4].copy_from_slice(b"TOF1");
    d[114..131].copy_from_slice(b"2019 (19.0.0.170)");
    d.extend(b"PMCZ");
    d.extend((tree.len() as u32).to_le_bytes());
    d.extend(miniz_oxide::deflate::compress_to_vec_zlib(tree, 6));
    d
}
#[test]
fn binary_sequences_are_read() {
    let seq = binary_seq(&[
        (true, "VIPath", "..\\Main.vi"),
        (true, "Description", "Calls Nothing.vi"),
        (true, "VIPath", "My Computer\\Old Filter.vi"),
        (true, "LibPath", "CommonSubsteps.dll"),
        (true, "LibPath", "kernel32.dll"),
        (true, "VIPath", "Somewhere Else.vi"),
        (true, "VIPath", "..\\Lost.vi"),
        (false, "ModelFile", "Our Model.seq"),
        (true, "SFPath", "PropertyExists(\"x\") ? a : b"),
    ]);
    let mut r = demo::records();
    r.extend(scan::scan("Seq/Test.seq", &seq));
    assert_eq!(r.last().unwrap().saved_by.as_deref(), Some("2019 (19.0.0.170)"));
    let a = analyze(r, Options::default());
    let me = a.find("Seq/Test.seq")[0];
    let to: Vec<&str> = a.edges.iter().filter(|e| e.from == me).map(|e| a.nodes[e.to as usize].path.as_str()).collect();
    assert!(to.contains(&"Main.vi"), "{to:?}");
    assert!(to.iter().any(|p| p.ends_with("Old Filter.vi")), "{to:?}");
    assert_eq!(to.len(), 6, "{to:?}");
    assert_eq!(names(&a, "not-beside-sequence"), ["Somewhere Else.vi", "Our Model.seq"]);
    assert!(names(&a, "missing-file").contains(&"Lost.vi".to_string()));
    assert!(a.to_install().any(|(_, p)| p.name == "NI TestStand"));
}
#[test]
fn damaged_binary_sequences_are_reported() {
    let good = binary_seq(&[(true, "VIPath", "a.vi")]);
    for cut in [5, 200, 1296, 1300, 1304, 1310, good.len() - 1] {
        assert!(scan::scan("x.seq", &good[..cut])[0].error.is_some(), "{cut}");
    }
}
#[test]
fn json_is_well_formed_and_safe_in_a_script_tag() {
    let mut r = demo::records();
    r[0].path = "</script><b>\"\u{2028}\\.vi".into();
    let j = report::json(&analyze(r, Options::default()), "x</script>");
    assert!(!j.contains("</script"));
    assert_eq!(j.matches('{').count(), j.matches('}').count());
}

/// Tiny xorshift, so failures repeat.
struct Rng(u64);
impl Rng {
    fn next(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n.max(1) as u64) as usize
    }
}
/// Damaged input must become an error, never a crash. Point `VINES_FUZZ_DIR` at a folder
/// of real files and raise `VINES_FUZZ_ROUNDS` to go further.
#[test]
fn survives_damaged_files() {
    let mut seeds: Vec<(String, Vec<u8>)> = demo::project();
    seeds.push(("x.seq".into(), binary_seq(&[(true, "VIPath", "a.vi"), (false, "SFPath", "b.seq")])));
    seeds.push(("x.llb".into(), demo::llb(&[("a.vi", demo::project()[0].1.clone())])));
    if let Ok(d) = std::env::var("VINES_FUZZ_DIR") {
        let mut st = vec![std::path::PathBuf::from(d)];
        while let Some(d) = st.pop() {
            for e in std::fs::read_dir(d).unwrap().flatten() {
                if e.path().is_dir() {
                    st.push(e.path());
                } else {
                    seeds.push((e.file_name().to_string_lossy().into(), std::fs::read(e.path()).unwrap()));
                }
            }
        }
    }
    let rounds = std::env::var("VINES_FUZZ_ROUNDS").ok().and_then(|s| s.parse().ok()).unwrap_or(40);
    let mut r = Rng(0x9E37_79B9_7F4A_7C15);
    for (name, data) in &seeds {
        for round in 0..rounds {
            let mut d = data.clone();
            match round % 4 {
                0 => d.truncate(r.next(d.len())),
                1 => {
                    // Large numbers in length and offset fields.
                    for _ in 0..1 + r.next(6) {
                        let at = r.next(d.len().saturating_sub(4));
                        let v = [u32::MAX, 0x7fff_ffff, 0x8000_0000, d.len() as u32][r.next(4)];
                        d[at..at + 4].copy_from_slice(&v.to_be_bytes());
                    }
                }
                2 => {
                    // Aim at the header and the block list, where the structure is.
                    let info = d.get(16..20).map_or(0, |b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]) as usize);
                    for _ in 0..1 + r.next(4) {
                        let base = if r.next(2) == 0 { 0 } else { info };
                        let at = (base + r.next(400)).min(d.len() - 1);
                        d[at] = r.next(256) as u8;
                    }
                }
                _ => {
                    for _ in 0..1 + r.next(24) {
                        let at = r.next(d.len());
                        d[at] = r.next(256) as u8;
                    }
                }
            }
            let recs = scan::scan(name, &d);
            if round % 8 == 0 {
                let a = analyze(recs, Options::default());
                let _ = report::json(&a, "x");
            }
        }
    }
}
#[test]
fn damaged_zips_and_tars_do_not_crash() {
    let mut r = Rng(42);
    for _ in 0..20_000 {
        let n = 22 + r.next(300);
        let mut d: Vec<u8> = (0..n).map(|_| r.next(256) as u8).collect();
        d[..4].copy_from_slice(b"PK\x03\x04");
        let e = n - 22;
        d[e..e + 4].copy_from_slice(b"PK\x05\x06");
        let at = r.next(e.max(1));
        d[e + 16..e + 20].copy_from_slice(&(at as u32).to_le_bytes());
        if at + 4 < e {
            d[at..at + 4].copy_from_slice(b"PK\x01\x02");
        }
        let _ = archive::unzip(&d, |_| true, |_, _| {});
        archive::untar(&d, |_| true, |_, _| {});
    }
}
#[test]
fn empty_input_is_fine() {
    let a = analyze(vec![], Options::default());
    assert!(!report::verdict(&a).0);
    assert!(report::json(&a, "").contains("\"files\":0"));
}

#[test]
fn files_that_are_not_read_are_checked_on_disk() {
    let proj = br#"<?xml version='1.0'?><Project Type="Project" LVVersion="20008000">
<Item Name="My Computer" Type="My Computer"><Item Name="app.ico" Type="Document" URL="../app.ico"/>
<Item Name="gone.ini" Type="Document" URL="../gone.ini"/><Item Name="Support" Type="Folder" URL="../Support">
</Item></Item></Project>"#;
    let r = || scan::scan("App/P.lvproj", proj);
    let on_disk = |p: &str| p == "App/app.ico" || p == "App/Support";
    let a = analyze(r(), Options { exists: Some(&on_disk), ..Default::default() });
    assert_eq!(names(&a, "missing-file"), ["gone.ini"]);
    // A browser or a zip only hands over the files Vines asked for, so it cannot tell.
    assert!(analyze(r(), Options::default()).findings.iter().all(|f| f.code != "missing-file"));
}
#[test]
fn the_nearest_of_two_equal_names_wins() {
    let v = demo::Vi { year: 20, build: "20.0.1", ..Default::default() };
    let mut r = Vec::new();
    for p in ["A/Lib/Do.vi", "B/Lib/Do.vi"] {
        r.extend(scan::scan(p, &demo::vi("Do.vi", &v)));
    }
    r.extend(scan::scan("B/Run.seq", &binary_seq(&[(true, "VIPath", "Do.vi")])));
    let a = analyze(r, Options::default());
    let me = a.find("B/Run.seq")[0];
    assert!(a.edges.iter().any(|e| e.from == me && a.nodes[e.to as usize].path == "B/Lib/Do.vi"));
}

#[test]
fn malleable_vis_lead_to_their_source() {
    let new =
        |calls: Vec<&'static str>, inside| demo::Vi { year: 24, build: "24.0", calls, inside, ..Default::default() };
    // A copy of `Sort.vim` that itself holds a copy of `Less.vim`.
    let less = demo::vi("x.vi", &new(vec!["../Less.vim"], None));
    let sort = demo::vi("x.vi", &new(vec!["Sort.vim", "442a73b9-8abb-42ef-a319-57e943e9f4ee.vi"], Some(less)));
    let calls = vec!["5f008cf9-0835-42d5-ab12-715ade7a221f.vi", "Instance           2 17Saved   Lissajous .vi"];
    let mut r = scan::scan("Top.vi", &demo::vi("Top.vi", &new(calls, Some(sort))));
    for v in ["Sort.vim", "Less.vim"] {
        r.extend(scan::scan(v, &demo::vi(v, &new(vec![], None))));
    }
    let a = analyze(r, Options::default());
    assert!(a
        .findings
        .iter()
        .all(|f| f.code != "missing-file" && f.code != "outside-missing" && f.code != "moved-file"));
    let top = a.find("Top.vi")[0];
    let mut to: Vec<&str> = a.load.of(top).iter().map(|&i| a.nodes[i as usize].path.as_str()).collect();
    to.sort();
    to.dedup();
    assert_eq!(to, ["Less.vim", "Sort.vim"]);
}
#[test]
fn packed_libraries_from_windows_are_not_damaged() {
    let mut d = b"MZ".to_vec();
    d.resize(512, 0);
    d.extend(b"LEIF\0\0\0\x22\x12\x09\0\x14\x8c\x10\x24\0\x80\0");
    let r = &scan::scan("Tools.lvlibp", &d)[0];
    assert!(r.error.is_none());
    assert_eq!(r.version.unwrap().product(), "LabVIEW 2024");
}

/// Damage behind the compression, where a random byte flip rarely gets to.
#[test]
fn survives_damaged_sequence_contents() {
    let whole = binary_seq(&[(true, "VIPath", "a.vi"), (false, "SFPath", "b.seq"), (true, "LibPath", "c.dll")]);
    let tree = miniz_oxide::inflate::decompress_to_vec_zlib(&whole[1304..]).unwrap();
    let mut r = Rng(0x2545_F491_4F6C_DD1D);
    for _ in 0..20_000 {
        let mut t = tree.clone();
        for _ in 0..1 + r.next(6) {
            let at = r.next(t.len());
            t[at] = [0, 1, 11, 255, r.next(256) as u8][r.next(5)];
        }
        t.truncate(r.next(t.len() * 4).max(1));
        let _ = scan::scan("x.seq", &seq_file(&t));
    }
}

/// A pretend LabVIEW folder. The class in it has a member that nothing calls.
struct Fake;
impl Install for Fake {
    fn read(&self, p: &str) -> Look {
        let new = |calls| demo::Vi { year: 20, build: "20.0.1", calls, ..Default::default() };
        match p {
            "<vilib>/T/T.lvclass" => Look::Found(
                br#"<?xml version='1.0'?><LVClass LVVersion="20008000"><Item Name="Do.vi" Type="VI" URL="../Do.vi"/></LVClass>"#
                    .to_vec(),
            ),
            "<vilib>/T/Do.vi" => Look::Found(demo::vi("Do.vi", &new(vec!["kernel32.dll", "lvanlys.dll"]))),
            _ => Look::Absent,
        }
    }
}
#[test]
fn installed_classes_bring_their_members() {
    let v = demo::Vi { year: 20, build: "20.0.1", calls: vec!["<vilib>/T/T.lvclass"], ..Default::default() };
    let a =
        analyze(scan::scan("Top.vi", &demo::vi("Top.vi", &v)), Options { install: Some(&Fake), ..Default::default() });
    let p: Vec<&str> = a.nodes.iter().map(|n| n.path.as_str()).collect();
    assert_eq!(p, ["Top.vi", "<vilib>/T/T.lvclass", "<vilib>/T/Do.vi"]);
    assert!(a.findings.iter().all(|f| f.code != "not-installed"));
}
