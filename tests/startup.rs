use std::process::Command;

#[test]
fn executable_reports_its_package_version() {
    let output = Command::new(env!("CARGO_BIN_EXE_rusty-tak"))
        .arg("--version")
        .output()
        .expect("launch rusty-tak");

    assert!(output.status.success());
    let expected = format!("Rusty TAK {}\n", env!("CARGO_PKG_VERSION"));
    assert_eq!(output.stdout, expected.as_bytes());
}
