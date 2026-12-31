//! Puts the icon and version details into the Windows program. Without a resource compiler
//! the program still builds, it only has no icon in Explorer.
use std::process::Command;
use std::{env, fs, path::Path};

fn main() {
    println!("cargo:rerun-if-changed=assets/vines.ico");
    println!("cargo:rerun-if-changed=build.rs");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let dir = env::var("CARGO_MANIFEST_DIR").unwrap();
    let out = env::var("OUT_DIR").unwrap();
    let v = env::var("CARGO_PKG_VERSION").unwrap();
    let n = format!("{},0", v.replace('.', ","));
    let ico = Path::new(&dir).join("assets/vines.ico").display().to_string().replace('\\', "/");
    let rc = format!(
        "1 ICON \"{ico}\"\n1 VERSIONINFO\nFILEVERSION {n}\nPRODUCTVERSION {n}\nFILEOS 0x40004\nFILETYPE 1\n{{\nBLOCK \"StringFileInfo\"\n{{\nBLOCK \"040904b0\"\n{{\nVALUE \"FileDescription\", \"Vines, dependency inspector for LabVIEW\"\nVALUE \"FileVersion\", \"{v}\"\nVALUE \"ProductName\", \"Vines\"\nVALUE \"ProductVersion\", \"{v}\"\nVALUE \"OriginalFilename\", \"vines.exe\"\n}}\n}}\nBLOCK \"VarFileInfo\"\n{{\nVALUE \"Translation\", 0x409, 1200\n}}\n}}\n"
    );
    let src = format!("{out}/vines.rc");
    fs::write(&src, rc).unwrap();
    let gnu = env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("gnu");
    let (obj, res) = (format!("{out}/vines.o"), format!("{out}/vines.res"));
    let run = |p: &str, args: &[&str]| Command::new(p).args(args).status().is_ok_and(|s| s.success());
    let (obj, ok) = if !gnu && run("rc.exe", &["/nologo", "/fo", &res, &src]) {
        (res, true)
    } else {
        let args = ["-O", "coff", "-i", &src, "-o", &obj];
        let ok = run("x86_64-w64-mingw32-windres", &args) || run("windres", &args);
        (obj, ok)
    };
    if ok {
        println!("cargo:rustc-link-arg-bins={obj}");
    } else {
        println!("cargo:warning=No resource compiler found, so the program will have no icon.");
    }
}
