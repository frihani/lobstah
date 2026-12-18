use super::*;
use crate::doctor_checks::Status;
use crate::doctor_facts::{Doc, Node};

fn found(label: &str, exe: &str) -> Found {
    Found { file: format!("/svc/{label}").into(), label: label.to_owned(), exe: exe.to_owned(), problem: None }
}

/// Runs the check on a missing default file, with this binary at `/opt/lobstah`.
fn run(named: bool, list: Vec<Found>) -> Check {
    let place: Place = Ok(("/svc/lobstah.service".into(), Doc { node: Node::Missing, text: None }));
    service(&place, &Installed { named, found: list }, Some(Path::new("/opt/lobstah")))
}

#[test]
fn one_service_under_a_custom_label_is_ok_and_names_the_label() {
    let c = run(false, vec![found("x.service", "/opt/lobstah")]);
    assert_eq!(c.status, Status::Ok);
    assert!(c.detail.contains("/svc/x.service") && c.detail.contains("label x.service"), "{}", c.detail);
}

#[test]
fn one_service_with_another_binary_warns_and_keeps_its_label_in_the_fix() {
    let c = run(false, vec![found("x.service", "/else/lobstah")]);
    assert_eq!((c.status, c.fix.as_deref()), (Status::Warn, Some("run `lobstah setup --label x.service`")));
}

#[test]
fn none_found_keeps_the_old_warning_and_fix() {
    let c = run(false, Vec::new());
    assert_eq!((c.status, c.fix.as_deref()), (Status::Warn, Some("run `lobstah setup`")));
}

#[test]
fn several_warn_with_every_file_and_the_choose_hint() {
    let c = run(false, vec![found("a.service", "/opt/lobstah"), found("b.service", "/opt/lobstah")]);
    assert_eq!((c.status, c.fix.as_deref()), (Status::Warn, Some(CHOOSE_HINT)));
    assert!(c.detail.contains("a.service") && c.detail.contains("b.service"), "{}", c.detail);
}

#[test]
fn a_named_label_ignores_the_found_services() {
    let c = run(true, vec![found("a.service", "/opt/lobstah"), found("b.service", "/opt/lobstah")]);
    let fix = c.fix.as_deref().unwrap_or_default();
    assert_eq!(c.status, Status::Warn);
    assert!(fix.starts_with("unset LOBSTAH_SERVICE_LABEL") && fix.contains("setup --remove --label <label>"), "{fix}");
    assert!(!fix.contains("run `lobstah setup`"), "{fix}");
    assert!(c.detail.contains("/svc/a.service") && c.detail.contains("label b.service"), "{}", c.detail);
}

#[test]
fn a_named_label_with_a_missing_file_and_one_service_found_says_to_set_that_label() {
    let c = run(true, vec![found("a.service", "/opt/lobstah")]);
    assert_eq!((c.status, c.fix.as_deref()), (Status::Warn, Some("set LOBSTAH_SERVICE_LABEL to a.service")));
}

#[test]
fn a_named_label_with_a_missing_file_and_nothing_found_says_to_run_setup() {
    let c = run(true, Vec::new());
    assert_eq!((c.status, c.fix.as_deref()), (Status::Warn, Some("run `lobstah setup`")));
    assert!(c.detail.contains("does not exist"), "{}", c.detail);
}

#[test]
fn a_named_label_with_its_file_present_is_judged_by_that_file() {
    let doc = Doc { node: Node::File { mode: 0o644 }, text: Some("ExecStart=/opt/lobstah daemon".to_owned()) };
    let place: Place = Ok(("/svc/n.service".into(), doc));
    let installed = Installed { named: true, found: vec![found("a.service", "/opt/lobstah")] };
    assert_eq!(service(&place, &installed, Some(Path::new("/opt/lobstah"))).status, Status::Ok);
}

fn flawed(label: &str) -> Found {
    Found {
        problem: Some(format!("/svc/{label} has a flaw; fix or remove the file by hand")),
        ..found(label, "/opt/lobstah")
    }
}

#[test]
fn a_found_service_with_a_problem_warns_naming_the_file_and_suggests_no_label() {
    let c = run(false, vec![flawed("a.service")]);
    let fix = c.fix.as_deref().unwrap_or_default();
    assert_eq!(c.status, Status::Warn);
    assert!(c.detail.contains("/svc/a.service") && !fix.contains("setup"), "{} / {fix}", c.detail);
    let named = run(true, vec![flawed("a.service")]);
    assert!(named.fix.as_deref().unwrap_or_default().contains("by hand"), "{named:?}");
    assert!(!named.fix.as_deref().unwrap_or_default().contains("set LOBSTAH_SERVICE_LABEL to"), "{named:?}");
}

#[test]
fn the_several_hint_has_no_pass_label_wording() {
    assert!(!CHOOSE_HINT.contains("pass --label"));
    assert!(CHOOSE_HINT.contains("`lobstah setup --remove --label <label>`"));
}

#[test]
fn an_unknown_place_or_binary_skips() {
    let installed = Installed { named: false, found: vec![found("a.service", "/opt/lobstah")] };
    let place: Place = Ok(("/svc/x".into(), Doc { node: Node::Missing, text: None }));
    assert_eq!(service(&place, &installed, None).status, Status::Skip);
    assert_eq!(service(&Err("no home".into()), &installed, Some(Path::new("/o"))).status, Status::Skip);
}
