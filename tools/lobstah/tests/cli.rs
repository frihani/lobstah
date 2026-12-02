use std::process::Command;

#[test]
fn version_flag_prints_the_package_version() {
    let output = Command::new(env!("CARGO_BIN_EXE_lobstah")).arg("--version").output().expect("run lobstah");
    assert!(output.status.success());
    let expected = format!("lobstah {}\n", env!("CARGO_PKG_VERSION"));
    assert_eq!(String::from_utf8_lossy(&output.stdout), expected);
}

#[test]
fn unknown_argument_exits_with_2() {
    let output = Command::new(env!("CARGO_BIN_EXE_lobstah")).arg("bogus").output().expect("run lobstah");
    assert_eq!(output.status.code(), Some(2));
}
