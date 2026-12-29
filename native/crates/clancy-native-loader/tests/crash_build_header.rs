//! A recorded build names every native crash entry's header, and the first valid one counts.

#[test]
fn a_native_crash_header_names_the_build() {
    let file = std::env::temp_dir().join(format!("clancy-crash-build-{}.log", std::process::id()));
    let _ = std::fs::remove_file(&file);
    clancy_native_loader::set_crash_build("   ");
    clancy_native_loader::set_crash_build("v3.1.6, bad");
    clancy_native_loader::set_crash_build("  v3.1.6-native  ");
    clancy_native_loader::set_crash_build("v9.9.9-native");
    clancy_native_loader::log_crashes_to(file.clone());
    clancy_native_loader::log_crash("clancy: test native crash");
    let text = std::fs::read_to_string(&file).unwrap();
    std::fs::remove_file(&file).unwrap();
    let lines: Vec<&str> = text.lines().collect();
    assert!(
        lines[0].starts_with("unix time ") && lines[0].ends_with(&format!(", process {}, build v3.1.6-native", std::process::id())),
        "{text}"
    );
    assert_eq!(lines[1], "clancy: test native crash");
}
