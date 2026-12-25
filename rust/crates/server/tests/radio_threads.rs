//! `std::thread::spawn` panics when no thread can be had. Nothing that stops a transmission may go that way: it uses
//! `aside` or `beside` (done in place then), or `Builder` with what follows from a refusal written out.

#[test]
fn nothing_on_a_stop_path_panics_for_want_of_a_thread() {
    // what starts a job (nothing is keyed before its thread runs) or only reads, and tests: none stops a transmission
    const ALLOWED: &[(&str, usize)] = &[
        ("rig_noise.rs", 3),
        ("rig_doppler.rs", 1),
        ("rig_scanner.rs", 1),
        ("rig_memjob.rs", 1),
        ("rig_vna_jobs.rs", 1),
        ("rig_watch.rs", 1),
        // the page's stream, and a test
        ("rig_routes.rs", 2),
        ("rig_lease.rs", 1),
    ];
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/radio");
    for f in std::fs::read_dir(dir).unwrap() {
        let path = f.unwrap().path();
        if path.extension().is_none_or(|e| e != "rs") {
            continue;
        }
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        let text = std::fs::read_to_string(&path).unwrap();
        let found = text.matches("thread::spawn(").count() + text.matches("s.spawn(").count();
        let allowed = ALLOWED.iter().find(|a| a.0 == name).map_or(0, |a| a.1);
        assert_eq!(found, allowed, "{name}");
    }
}
