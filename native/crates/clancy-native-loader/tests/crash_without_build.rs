//! Without a recorded build, a native crash entry keeps the header it always had.

#[test]
fn a_crash_without_build_keeps_the_legacy_header() {
    let file = std::env::temp_dir().join(format!("clancy-crash-legacy-{}.log", std::process::id()));
    let _ = std::fs::remove_file(&file);
    clancy_native_loader::log_crashes_to(file.clone());
    clancy_native_loader::log_crash("clancy: test legacy crash");
    let text = std::fs::read_to_string(&file).unwrap();
    std::fs::remove_file(&file).unwrap();
    let lines: Vec<&str> = text.lines().collect();
    assert!(
        lines[0].starts_with("unix time ") && lines[0].ends_with(&format!(", process {}", std::process::id())) && !lines[0].contains("build"),
        "{text}"
    );
    assert_eq!(lines[1], "clancy: test legacy crash");
}
