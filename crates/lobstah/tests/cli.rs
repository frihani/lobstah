use std::process::Command;

#[test]
fn version_flag_prints_the_package_version() {
    let output = Command::new(env!("CARGO_BIN_EXE_lobstah")).arg("--version").output().expect("run lobstah");
    assert!(output.status.success());
    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 4, "{text}");
    assert_eq!(lines.first().copied(), Some(format!("lobstah {}", env!("CARGO_PKG_VERSION"))).as_deref());
    assert!(lines.get(1).is_some_and(|l| l.starts_with("  commit: ") && l.len() > "  commit: ".len()), "{text}");
    let date = lines.get(2).and_then(|l| l.strip_prefix("  built:  ")).unwrap_or("");
    let b = date.as_bytes();
    assert!(
        b.len() == 10
            && b.iter().enumerate().all(|(i, c)| if i == 4 || i == 7 { *c == b'-' } else { c.is_ascii_digit() }),
        "{text}"
    );
    assert!(lines.get(3).is_some_and(|l| l.starts_with("  rust:") && l.contains('/')), "{text}");
}

#[test]
fn unknown_argument_exits_with_2() {
    let output = Command::new(env!("CARGO_BIN_EXE_lobstah")).arg("bogus").output().expect("run lobstah");
    assert_eq!(output.status.code(), Some(2));
}
