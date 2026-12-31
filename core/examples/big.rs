//! Writes a very large made-up project for speed tests: `big <folder> <libraries> <VIs in each>`.
use vines_core::demo::{library, vi, Vi};
fn main() -> std::io::Result<()> {
    let a: Vec<String> = std::env::args().collect();
    let root = std::path::PathBuf::from(&a[1]);
    let (libs, vis): (usize, usize) = (a[2].parse().unwrap(), a[3].parse().unwrap());
    let mut h = 7u64;
    let mut rnd = |n: usize| {
        h = h.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (h >> 33) as usize % n.max(1)
    };
    const NAMES: [&str; 12] = [
        "Motor", "Camera", "Report", "Logger", "Limits", "Relay", "Scope", "Barcode", "Database", "Recipe", "Sequence",
        "Fixture",
    ];
    const VERBS: [&str; 10] =
        ["Read", "Write", "Open", "Close", "Configure", "Check", "Parse", "Update", "Wait For", "Reset"];
    const NOUNS: [&str; 9] =
        ["Channel", "Status", "Value", "Reference", "Settings", "Error", "Result", "Buffer", "Window"];
    let dir = |l: usize| format!("Station {}/{} {}", l % 9 + 1, NAMES[l % 12], l);
    let name = |v: usize| {
        format!(
            "{} {}{}.vi",
            VERBS[v % 10],
            NOUNS[v / 10 % 9],
            if v < 90 { String::new() } else { format!(" {}", v / 90) }
        )
    };
    for l in 0..libs {
        let d = root.join(dir(l));
        std::fs::create_dir_all(&d)?;
        let lib = format!("{} {l}.lvlib", NAMES[l % 12]);
        let mut items = Vec::new();
        for v in 0..vis {
            let mut calls = Vec::new();
            for _ in 0..rnd(6) {
                if v + 1 < vis {
                    calls.push(name(v + 1 + rnd(vis - v - 1)));
                }
            }
            if rnd(3) == 0 && l + 1 < libs {
                let o = (l + 1 + rnd(25)).min(libs - 1);
                calls.push(format!("../../{}/{}", dir(o), name(rnd(vis))));
            }
            if rnd(12) == 0 {
                calls.push("<vilib>/DAQmx/read.llb/DAQmx Read (Analog 1D Wfm NChan NSamp).vi".into());
            }
            if rnd(900) == 0 {
                calls.push(format!("../Old/Gone {l}.vi"));
            }
            let calls = calls.iter().map(|s| s.as_str()).collect();
            let n = name(v);
            std::fs::write(
                d.join(&n),
                vi(
                    &n,
                    &Vi {
                        year: 20,
                        build: "20.0.1",
                        lib: Some((&lib, &lib)),
                        calls,
                        colour: [0x98, 0x78, 11, 0x5e, 35, 0x9f][l % 6],
                        ..Default::default()
                    },
                ),
            )?;
            items.push(n);
        }
        let items: Vec<&str> = items.iter().map(|s| s.as_str()).collect();
        std::fs::write(d.join(&lib), library("Library", 20, None, &items))?;
    }
    Ok(())
}
