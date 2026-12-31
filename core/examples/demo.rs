//! Writes the demo project to a folder: `demo <folder>`.
fn main() -> std::io::Result<()> {
    let root = std::path::PathBuf::from(std::env::args().nth(1).expect("folder"));
    for (p, b) in vines_core::demo::project() {
        let f = root.join(p);
        std::fs::create_dir_all(f.parent().unwrap())?;
        std::fs::write(f, b)?;
    }
    Ok(())
}
