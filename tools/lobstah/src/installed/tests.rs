use super::*;
use crate::output::sink::Sink;
use crate::service::{ServiceSpec, launchd_plist, systemd_unit};
use crate::testdir::TestDir;
use std::os::unix::fs::PermissionsExt;

const SPEC: ServiceSpec<'static> = ServiceSpec {
    label: "com.lobstah.daemon.lily",
    exe: "/opt/bin/lobstah",
    path: "/usr/bin",
    log_dir: "/logs",
    env: &[],
};

const GO_PLIST: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<plist version=\"1.0\"><dict>\n\
<key>ProcessType</key><string>Background</string>\n\
<key>EnvironmentVariables</key><dict><key>PATH</key><string>/usr/bin</string></dict>\n\
<key>ProgramArguments</key>\n<array>\n  <string>/Users/x/go/bin/lobstah</string>\n  <string>daemon</string>\n</array>\n\
<key>Label</key>\n<string>com.lobstah.daemon.go</string>\n</dict></plist>\n";

const MAINTAIN: &str = "<plist><dict><key>Label</key><string>com.lobstah.lily.maintain-reminders</string>\
<key>ProgramArguments</key><array><string>/opt/bin/lobstah</string><string>maintain</string>\
<string>--phase</string><string>reminders</string></array></dict></plist>";

const KEYSTONE: &str = "<plist><dict><key>Label</key><string>com.google.keystone.agent</string>\
<key>ProgramArguments</key><array><string>/Library/Google/GoogleSoftwareUpdate/Keystone</string>\
<string>-runMode</string></array></dict></plist>";

fn here(file: &str) -> PathBuf {
    PathBuf::from(file)
}

#[test]
fn a_plist_written_by_the_service_module_is_found_with_label_and_binary() {
    let f = parse(Platform::Macos, &here("/d/com.lobstah.daemon.lily.plist"), &launchd_plist(&SPEC), None).unwrap();
    assert_eq!((f.label.as_str(), f.exe.as_str()), ("com.lobstah.daemon.lily", "/opt/bin/lobstah"));
    assert_eq!(f.file, here("/d/com.lobstah.daemon.lily.plist"));
}

#[test]
fn a_unit_written_by_the_service_module_is_found_with_the_file_name_as_label() {
    let f = parse(Platform::Linux, &here("/d/lily.service"), &systemd_unit(&SPEC), None).unwrap();
    assert_eq!((f.label.as_str(), f.exe.as_str()), ("lily.service", "/opt/bin/lobstah"));
}

#[test]
fn escaped_paths_come_back_as_written() {
    let spec = ServiceSpec { exe: "/o p/a&b/100%/$x/lobstah", ..SPEC };
    let plist = parse(Platform::Macos, &here("/d/a.plist"), &launchd_plist(&spec), None).unwrap();
    assert_eq!(plist.exe, spec.exe);
    let unit = parse(Platform::Linux, &here("/d/a.service"), &systemd_unit(&spec), None).unwrap();
    assert_eq!(unit.exe, spec.exe);
}

#[test]
fn a_go_style_plist_with_other_key_order_is_found() {
    let f = parse(Platform::Macos, &here("/d/whatever.plist"), GO_PLIST, None).unwrap();
    assert_eq!((f.label.as_str(), f.exe.as_str()), ("com.lobstah.daemon.go", "/Users/x/go/bin/lobstah"));
}

#[test]
fn a_binary_with_another_name_counts_only_when_it_is_this_binary() {
    let text = launchd_plist(&ServiceSpec { exe: "/opt/bin/lobstah-rs", ..SPEC });
    assert!(parse(Platform::Macos, &here("/d/a.plist"), &text, None).is_none());
    let this = Path::new("/opt/bin/lobstah-rs");
    assert!(parse(Platform::Macos, &here("/d/a.plist"), &text, Some(this)).is_some());
}

#[test]
fn unrelated_services_do_not_count() {
    assert!(parse(Platform::Macos, &here("/d/com.google.keystone.agent.plist"), KEYSTONE, None).is_none());
    let name = here("/d/com.lobstah.lily.maintain-reminders.plist");
    assert!(parse(Platform::Macos, &name, MAINTAIN, None).is_none());
    let unit = "[Service]\nExecStart=\"/opt/bin/lobstah\" maintain --phase reminders\n";
    assert!(parse(Platform::Linux, &here("/d/m.service"), unit, None).is_none());
    assert!(
        parse(Platform::Linux, &here("/d/m.service"), "[Service]\nExecStart=/usr/bin/other daemon\n", None).is_none()
    );
    assert!(parse(Platform::Linux, &here("/d/m.service"), "garbage", None).is_none());
}

#[test]
fn a_plain_unit_line_and_exec_prefixes_are_read() {
    let f = parse(Platform::Linux, &here("/d/a.service"), "[Service]\nExecStart=-/x/lobstah daemon --flag\n", None);
    assert_eq!(f.unwrap().exe, "/x/lobstah");
}

#[test]
fn the_wrong_file_type_for_the_platform_does_not_count() {
    assert!(parse(Platform::Macos, &here("/d/a.service"), &launchd_plist(&SPEC), None).is_none());
    assert!(parse(Platform::Linux, &here("/d/a.plist"), &systemd_unit(&SPEC), None).is_none());
}

fn put(dir: &Path, name: &str, text: &str) {
    fs::write(dir.join(name), text).unwrap();
}

#[test]
fn a_directory_scan_skips_backups_unreadable_files_and_unrelated_ones() {
    let t = TestDir::new();
    let dir = t.0.join("scan");
    fs::create_dir_all(&dir).unwrap();
    put(&dir, "b.service", &systemd_unit(&SPEC));
    put(&dir, "a.service", &systemd_unit(&SPEC));
    put(&dir, "a.service.bak", &systemd_unit(&SPEC));
    put(&dir, "other.service", "[Service]\nExecStart=/bin/true\n");
    fs::write(dir.join("binary.service"), [0xff, 0xfe, 0x00]).unwrap();
    put(&dir, "locked.service", &systemd_unit(&SPEC));
    fs::set_permissions(dir.join("locked.service"), fs::Permissions::from_mode(0o000)).unwrap();
    fs::create_dir(dir.join("dir.service")).unwrap();
    let labels: Vec<String> = scan_dir(Platform::Linux, &dir, None).into_iter().map(|f| f.label).collect();
    let readable_as_root = fs::read_to_string(dir.join("locked.service")).is_ok();
    let want: &[&str] =
        if readable_as_root { &["a.service", "b.service", "locked.service"] } else { &["a.service", "b.service"] };
    assert_eq!(labels, want);
    assert!(scan_dir(Platform::Linux, &t.0.join("missing"), None).is_empty());
}

#[test]
fn several_services_are_listed_in_the_refusal() {
    let text = Several(vec!["a".into(), "b".into()]).to_string();
    assert!(text.contains("(a, b)") && text.contains("--label") && text.contains("setup --remove --label <label>"));
    assert!(!text.contains('\n'));
}

#[test]
fn a_plist_whose_label_differs_from_the_file_stem_reports_both_names() {
    let f = parse(Platform::Macos, &here("/d/other.plist"), GO_PLIST, None).unwrap();
    let why = f.problem.unwrap();
    assert!(why.contains("/d/other.plist") && why.contains("com.lobstah.daemon.go") && why.contains("other"), "{why}");
    assert!(why.contains("by hand") && !why.contains('\n'), "{why}");
    let same = parse(Platform::Macos, &here("/d/com.lobstah.daemon.go.plist"), GO_PLIST, None).unwrap();
    assert!(same.problem.is_none());
}

#[test]
fn a_large_file_and_a_file_with_another_suffix_are_skipped_before_any_read() {
    let t = TestDir::new();
    let dir = t.0.join("big");
    fs::create_dir_all(&dir).unwrap();
    let pad = "# pad\n".repeat(11_000);
    put(&dir, "big.service", &format!("[Service]\n{pad}ExecStart=/opt/bin/lobstah daemon\n"));
    put(&dir, "ok.service", &systemd_unit(&SPEC));
    put(&dir, "locked.txt", &systemd_unit(&SPEC));
    fs::set_permissions(dir.join("locked.txt"), fs::Permissions::from_mode(0o000)).unwrap();
    let labels: Vec<String> = scan_dir(Platform::Linux, &dir, None).into_iter().map(|f| f.label).collect();
    assert_eq!(labels, ["ok.service"]);
    assert!(wanted(Platform::Linux, "a.service") && !wanted(Platform::Linux, "a.plist"));
    assert!(wanted(Platform::Macos, "a.plist") && !wanted(Platform::Macos, "a.service.bak"));
}

fn inputs(platform: Platform, dir: &Path, label: Option<&str>) -> Inputs {
    let dir_text = dir.to_string_lossy().into_owned();
    let label = label.map(str::to_owned);
    let lookup = move |name: &str| -> Option<std::ffi::OsString> {
        match name {
            "HOME" | "LOBSTAH_SERVICE_DIR" => Some(dir_text.clone().into()),
            "LOBSTAH_SERVICE_LABEL" => label.clone().map(Into::into),
            _ => None,
        }
    };
    Inputs::resolve(platform, Some(Path::new("/opt/bin/lobstah")), 1000, lookup, |p| p.is_dir()).unwrap()
}

#[test]
fn a_found_label_that_fails_the_label_check_is_marked_with_the_file() {
    let t = TestDir::new();
    let bad = Found { file: here("/d/a.plist"), label: "bad label".into(), exe: "/x/lobstah".into(), problem: None };
    let good = Found { file: here("/d/b.plist"), label: "good".into(), exe: "/x/lobstah".into(), problem: None };
    let out = annotate(&inputs(Platform::Macos, &t.0, None), vec![bad, good]);
    assert!(out[0].problem.as_deref().is_some_and(|w| w.contains("/d/a.plist") && w.contains("bad label")));
    assert!(out[1].problem.is_none());
}

fn linux_dir(names: &[&str]) -> (TestDir, PathBuf) {
    let t = TestDir::new();
    let dir = t.0.join("svc");
    fs::create_dir_all(&dir).unwrap();
    names.iter().for_each(|n| put(&dir, n, &systemd_unit(&SPEC)));
    (t, dir)
}

#[test]
fn a_plain_choice_refuses_a_lone_service_whose_label_is_not_valid() {
    let (_t, dir) = linux_dir(&["bad label.service"]);
    let sink = Sink::default();
    let err = choose_install_target(&mut &sink, &inputs(Platform::Linux, &dir, None), None).unwrap_err().to_string();
    assert!(err.contains("bad label.service") && err.contains("by hand") && !err.contains('\n'), "{err}");
    assert!(choose_target(&mut &sink, &inputs(Platform::Linux, &dir, None), None).is_err());
}

#[test]
fn a_named_label_lists_each_other_service_on_install_only() {
    let (_t, dir) = linux_dir(&["lily.service", "mia.service"]);
    let sink = Sink::default();
    let target = choose_install_target(&mut &sink, &inputs(Platform::Linux, &dir, None), Some("lily")).unwrap();
    assert_eq!(target.label, "lily.service");
    let text = sink.text();
    assert!(text.contains("another Lobstah service is installed: mia.service ("), "{text}");
    assert!(!text.contains("lily.service ("), "{text}");
    assert!(text.contains("fight for the daemon lock") && text.contains("setup --remove --label <label>"), "{text}");
    assert_eq!(text.lines().count(), 2, "{text}");
    let quiet = Sink::default();
    choose_target(&mut &quiet, &inputs(Platform::Linux, &dir, Some("lily")), None).unwrap();
    assert!(quiet.text().is_empty());
}
