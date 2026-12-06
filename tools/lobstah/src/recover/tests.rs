use super::*;
use crate::output::sink::Sink;
use std::cell::RefCell;

struct Daemon {
    sent: RefCell<Vec<Value>>,
    interrupted: Vec<Value>,
}

impl Daemon {
    fn new(titles: &[&str]) -> Self {
        let interrupted = titles.iter().enumerate().map(|(i, t)| json!({"id": format!("id{i}"), "title": t})).collect();
        Self { sent: RefCell::new(Vec::new()), interrupted }
    }

    fn call(&self, params: &Value) -> Value {
        self.sent.borrow_mut().push(params.clone());
        let selector = params["selector"].as_str();
        match (selector, params["action"].as_str()) {
            (None, _) => json!({"summary": {"interrupted": self.interrupted}}),
            (Some(id), None) => {
                json!({"report": {"task_id": id, "title": format!("T-{id}"), "recovery": "INTERRUPTED_WORK"}})
            }
            (Some(id), Some(_)) => json!({"started": true, "task_id": id, "tmux_session": "s"}),
        }
    }

    fn actions(&self) -> Vec<String> {
        self.sent.borrow().iter().filter_map(|p| p["action"].as_str().map(str::to_owned)).collect()
    }
}

fn go(d: &Daemon, stdin: &str, selector: &str, yes: bool) -> (Outcome, String) {
    let out = Sink::default();
    let outcome = run(|_, p| Ok(d.call(p)), &mut stdin.as_bytes(), &mut &out, selector, yes, Terminal::Yes).unwrap();
    (outcome, out.text())
}

#[test]
fn choices_follow_the_line() {
    assert_eq!(decide(None), Choice::NoDecision);
    assert_eq!(decide(Some("")), Choice::Recover);
    assert_eq!(decide(Some("  ")), Choice::Recover);
    assert_eq!(decide(Some("n")), Choice::Leave);
}

#[test]
fn read_line_reads_one_line_at_a_time() {
    let mut input = "a\r\nb".as_bytes(); // no-mut: the reader advances
    assert_eq!(read_line(&mut input).as_deref(), Some("a"));
    assert_eq!(read_line(&mut input).as_deref(), Some("b"));
    assert_eq!(read_line(&mut input), None);
}

#[test]
fn nothing_interrupted_says_so() {
    let (outcome, text) = go(&Daemon::new(&[]), "", "", false);
    assert_eq!((outcome, text.as_str()), (Outcome::Finished, "Nothing needs recovery.\n"));
}

#[test]
fn empty_stdin_leaves_the_task_paused_and_sends_no_action() {
    let d = Daemon::new(&["one"]);
    let (outcome, text) = go(&d, "", "", false);
    assert_eq!(outcome, Outcome::Finished);
    assert!(text.contains("T-id0") && text.contains("Claude was working when the runtime disappeared.\n"), "{text}");
    assert!(text.ends_with("Left paused.\n"), "{text}");
    assert!(d.actions().is_empty());
}

#[test]
fn enter_recovers_and_other_text_sends_leave() {
    let d = Daemon::new(&[]);
    let (outcome, _) = go(&d, "\n", "abc", false);
    assert!(matches!(outcome, Outcome::Attach(_)));
    assert_eq!(d.actions(), ["recover"]);
    let d = Daemon::new(&[]);
    let (outcome, text) = go(&d, "n\n", "abc", false);
    assert_eq!((outcome, d.actions()), (Outcome::Finished, vec!["leave".to_owned()]));
    assert!(text.ends_with("Left paused.\n"));
}

#[test]
fn yes_recovers_without_reading_input() {
    let d = Daemon::new(&[]);
    let (outcome, text) = go(&d, "", "abc", true);
    assert!(matches!(outcome, Outcome::Attach(_)));
    assert!(!text.contains("[Enter]"), "{text}");
    assert_eq!(d.actions(), ["recover"]);
}

#[test]
fn several_tasks_are_listed_and_a_number_picks_one() {
    let d = Daemon::new(&["one", "two"]);
    let (outcome, text) = go(&d, "2\n\n", "", false);
    assert!(matches!(outcome, Outcome::Attach(_)));
    assert!(text.contains("2 tasks need recovery:") && text.contains("T-id1"), "{text}");
    let (outcome, text) = go(&Daemon::new(&["one", "two"]), "x\n", "", false);
    assert_eq!((outcome, text.ends_with("Left as they are.\n")), (Outcome::Finished, true));
}

#[test]
fn the_plan_follows_the_flags_and_the_terminal() {
    use Consent::{Given, Missing};
    use Step::{Ask, List, Preview, Recover, Refuse};
    use Target::{Any, Named};
    use Terminal::{No, Yes};
    let table = [
        (Named, Missing, No, Preview),
        (Named, Missing, Yes, Ask),
        (Named, Given, No, Recover),
        (Named, Given, Yes, Recover),
        (Any(1), Missing, No, List),
        (Any(3), Missing, No, List),
        (Any(1), Missing, Yes, Ask),
        (Any(3), Missing, Yes, Ask),
        (Any(1), Given, No, Recover),
        (Any(1), Given, Yes, Recover),
        (Any(2), Given, No, Refuse),
        (Any(2), Given, Yes, Refuse),
    ];
    for (target, consent, terminal, want) in table {
        assert_eq!(plan(target, consent, terminal), want, "{target:?} {consent:?} {terminal:?}");
    }
}

fn go_without_terminal(d: &Daemon, selector: &str, yes: bool) -> (Result<Outcome, Failure>, String) {
    let out = Sink::default();
    let mut stdin = "\n".as_bytes(); // no-mut: the reader advances
    let result = run(|_, p| Ok(d.call(p)), &mut stdin, &mut &out, selector, yes, Terminal::No);
    assert_eq!(stdin, b"\n", "stdin was read");
    (result, out.text())
}

#[test]
fn no_terminal_and_no_task_lists_and_asks_nothing() {
    let d = Daemon::new(&["One"]);
    let (result, text) = go_without_terminal(&d, "", false);
    assert!(matches!(result, Ok(Outcome::Finished)));
    assert_eq!(text, "1 task needs recovery:\n  1  One\n");
    assert!(d.actions().is_empty());
}

#[test]
fn no_terminal_and_a_task_previews_and_refuses_with_a_usage_error() {
    let d = Daemon::new(&["One"]);
    let (result, text) = go_without_terminal(&d, "id0", false);
    assert!(result.unwrap_err().is::<Usage>());
    assert!(text.contains("Claude was working"), "{text}");
    assert!(d.actions().is_empty());
}

#[test]
fn yes_with_several_tasks_and_no_name_refuses_and_recovers_nothing() {
    let d = Daemon::new(&["One", "Two"]);
    let (result, text) = go_without_terminal(&d, "", true);
    assert!(result.unwrap_err().is::<Usage>());
    assert!(text.contains("2 tasks need recovery:") && text.contains("Two"), "{text}");
    assert!(d.actions().is_empty());
}

#[test]
fn yes_with_one_task_and_no_name_recovers_without_a_question() {
    let d = Daemon::new(&["One"]);
    let (result, text) = go_without_terminal(&d, "", true);
    assert!(matches!(result, Ok(Outcome::Attach(_))));
    assert!(!text.contains('>'), "{text}");
    assert_eq!(d.actions(), ["recover"]);
}
