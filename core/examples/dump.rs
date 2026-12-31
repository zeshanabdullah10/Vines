fn main() {
    for a in std::env::args().skip(1) {
        let d = std::fs::read(&a).unwrap();
        for r in vines_core::scan::scan(&a, &d) {
            println!(
                "{} {:?} {:?} {:?} complete={} flags={:b} own={:?} err={:?}",
                r.path, r.kind, r.version, r.saved_by, r.complete, r.flags, r.owner, r.error
            );
            for l in &r.links {
                println!("   {:?} {:?} {:?}", l.role, l.name, l.path);
            }
        }
    }
}
