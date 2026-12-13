use super::*;
use alloc::string::ToString;

fn agent(text: &str) -> Agent {
    parse(text).map(|c| c.agent).unwrap_or_default()
}

fn err(text: &str) -> (&'static str, usize) {
    match parse(text) {
        Err(e) => (e.key, e.line),
        Ok(c) => panic!("accepted: {c:?}"),
    }
}

#[test]
fn the_defaults_are_the_go_defaults() {
    let d = Agent::default();
    assert_eq!(agent("version: 1\n"), d);
    assert_eq!(agent("agent:\n  identity:\n  daily_memory_days: ~\n"), d);
    assert_eq!((d.identity, d.long_term_memory, d.daily_memory_days, d.related_work), (true, true, 2, true));
    assert_eq!((d.bootstrap_max_chars, d.user_max_chars, d.bootstrap_total_max_chars), (20_000, 4000, 60_000));
    assert_eq!(d.workspace, None);
}

#[test]
fn each_key_can_be_set() {
    let a = agent(
        "agent:\n  workspace: ~/ws\n  identity: false\n  long_term_memory: no\n  daily_memory_days: 0\n  related_work: off\n  bootstrap_max_chars: 10\n  user_max_chars: 5\n  bootstrap_total_max_chars: 99\n",
    );
    assert_eq!(a.workspace.as_deref(), Some("~/ws"));
    assert_eq!((a.identity, a.long_term_memory, a.related_work), (false, false, false));
    assert_eq!(
        (a.daily_memory_days, a.bootstrap_max_chars, a.user_max_chars, a.bootstrap_total_max_chars),
        (0, 10, 5, 99)
    );
}

#[test]
fn a_bad_value_names_the_key_and_the_line_only() {
    assert_eq!(err("agent:\n  workspace: [a]\n"), ("agent.workspace", 2));
    assert_eq!(err("agent:\n  identity: maybe\n"), ("agent.identity", 2));
    assert_eq!(err("agent:\n  long_term_memory: 3\n"), ("agent.long_term_memory", 2));
    assert_eq!(err("agent:\n  daily_memory_days: two\n"), ("agent.daily_memory_days", 2));
    assert_eq!(err("agent:\n  related_work: '1'\n"), ("agent.related_work", 2));
    assert_eq!(err("agent:\n  bootstrap_max_chars: 1.5\n"), ("agent.bootstrap_max_chars", 2));
    assert_eq!(err("agent:\n  user_max_chars: '4'\n"), ("agent.user_max_chars", 2));
    assert_eq!(err("agent:\n  bootstrap_total_max_chars: x\n"), ("agent.bootstrap_total_max_chars", 2));
    let shown = parse("agent:\n  identity: secretvalue\n").map_err(|e| e.to_string()).err().unwrap_or_default();
    assert!(!shown.contains("secretvalue"), "{shown}");
}

#[test]
fn the_go_checks_hold() {
    assert_eq!(err("agent:\n  daily_memory_days: -1\n"), ("agent.daily_memory_days", 0));
    assert_eq!(err("agent:\n  bootstrap_max_chars: 0\n"), ("agent.bootstrap_max_chars", 0));
    assert_eq!(err("agent:\n  user_max_chars: 0\n"), ("agent.user_max_chars", 0));
    assert_eq!(
        err("agent:\n  bootstrap_max_chars: 100\n  bootstrap_total_max_chars: 99\n"),
        ("agent.bootstrap_total_max_chars", 0)
    );
    assert!(parse("agent:\n  bootstrap_max_chars: 100\n  bootstrap_total_max_chars: 100\n").is_ok());
}

#[test]
fn the_caps_are_not_checked_when_identity_is_off() {
    let text = "agent:\n  identity: false\n  bootstrap_max_chars: 0\n  user_max_chars: -5\n";
    assert_eq!(agent(text).bootstrap_max_chars, 0);
    assert_eq!(err("agent:\n  identity: false\n  daily_memory_days: -1\n"), ("agent.daily_memory_days", 0));
}

#[test]
fn a_repeat_or_a_second_block_is_refused() {
    assert_eq!(err("agent:\n  identity: true\n  identity: false\n"), ("agent.identity", 3));
    assert_eq!(err("agent:\n  identity: true\nagent:\n"), ("agent", 3));
    assert_eq!(err("agent:\n    identity: true\n  related_work: true\n"), ("agent", 3));
}

#[test]
fn an_unknown_key_is_ignored_and_other_blocks_still_read() {
    let c = parse("agent:\n  mood: calm\n  identity: false\ntelegram:\n  chat_id: 4\n").unwrap_or_default();
    assert_eq!((c.agent.identity, c.telegram.chat_id), (false, 4));
}
