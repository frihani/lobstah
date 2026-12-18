use super::*;
use crate::picker::testkit::{Ev, Fake, NOW};

fn listing(tasks: Value) -> impl Fn(&str, &Value) -> Result<Value, Failure> {
    move |method, _| {
        assert_eq!(method, "task.list");
        Ok(json!({ "tasks": tasks }))
    }
}

fn task(id: &str, title: &str, lifecycle: &str) -> Value {
    json!({"id": id, "short_id": &id[..2], "title": title, "slug": title, "lifecycle": lifecycle,
        "turn": "IDLE", "runtime": "LIVE", "tmux_alive": true, "updated_at": "2026-01-01T00:00:00Z"})
}

fn two_tasks() -> Value {
    json!([task("aa1", "first", "open"), task("bb2", "second", "done")])
}

fn pick(kind: Pick, tasks: Value, script: Vec<Ev>, input: &str) -> (Result<Option<Value>, Failure>, String, Fake) {
    // no-mut: the fake records what the picker does
    let mut fake = Fake::new(script);
    // no-mut: the selector writes its prompt here
    let mut out: Vec<u8> = Vec::new();
    let rpc = listing(tasks);
    let got = pick_full(kind, &rpc, (&mut input.as_bytes(), &mut out), Some(&mut fake), (&|| NOW, false));
    (got, String::from_utf8_lossy(&out).into_owned(), fake)
}

impl Tty for &mut Fake {
    fn read(&mut self, buf: &mut [u8], wait: Option<std::time::Duration>) -> std::io::Result<usize> {
        (**self).read(buf, wait)
    }
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<()> {
        (**self).write(bytes)
    }
    fn size(&self) -> (u16, u16) {
        (**self).size()
    }
    fn resized(&mut self) -> bool {
        (**self).resized()
    }
    fn enter_raw(&mut self) -> std::io::Result<()> {
        (**self).enter_raw()
    }
    fn restore(&mut self) -> std::io::Result<()> {
        (**self).restore()
    }
    fn discard_input(&mut self) {
        (**self).discard_input();
    }
}

fn id_of(got: Result<Option<Value>, Failure>) -> Option<String> {
    got.ok().flatten().map(|t| field(&t, "id").to_owned())
}

#[test]
fn a_terminal_runs_the_picker_and_returns_the_task() {
    let (got, out, fake) = pick(Pick::Attach, two_tasks(), vec![Ev::Bytes(b"\r")], "");
    assert_eq!(id_of(got).as_deref(), Some("aa1"));
    assert!(out.is_empty() && fake.restored == 1);
}

#[test]
fn a_cancel_returns_none() {
    let (got, _, _) = pick(Pick::Attach, two_tasks(), vec![Ev::Bytes(b"\x03")], "");
    assert!(matches!(got, Ok(None)));
}

#[test]
fn no_task_in_scope_is_the_empty_text_and_the_terminal_is_not_touched() {
    let tasks = json!([task("bb2", "second", "done")]);
    let (got, _, fake) = pick(Pick::Stop, tasks, vec![Ev::Bytes(b"\r")], "");
    assert_eq!(got.err().map(|e| e.to_string()).as_deref(), Some(Pick::Stop.empty()));
    assert!(fake.writes.is_empty());
    let (got, _, _) = pick(Pick::Attach, json!([]), Vec::new(), "");
    assert_eq!(got.err().map(|e| e.to_string()).as_deref(), Some(Pick::Attach.empty()));
}

#[test]
fn a_command_that_lists_by_activity_keeps_the_line_selector() {
    let (got, out, fake) = pick(
        Pick::Archive,
        json!([task("bb2", "second", "done"), task("cc3", "third", "archived")]),
        Vec::new(),
        "2\n",
    );
    assert_eq!(id_of(got).as_deref(), Some("cc3"));
    assert!(out.contains("Choose 1-2") && fake.writes.is_empty());
}

#[test]
fn a_failed_raw_mode_falls_back_to_the_line_selector() {
    // no-mut: the fake records what the picker does
    let mut fake = Fake::new(Vec::new());
    fake.fail_enter = true;
    // no-mut: the selector writes its prompt here
    let mut out: Vec<u8> = Vec::new();
    let rpc = listing(two_tasks());
    let got = pick_full(Pick::Attach, &rpc, (&mut "2\n".as_bytes(), &mut out), Some(&mut fake), (&|| NOW, false));
    assert_eq!(id_of(got).as_deref(), Some("bb2"));
    assert!(String::from_utf8_lossy(&out).contains("Attach to which task?"));
}

#[test]
fn no_terminal_uses_the_line_selector_and_end_of_input_cancels() {
    let rpc = listing(two_tasks());
    // no-mut: the selector writes its prompt here
    let mut out: Vec<u8> = Vec::new();
    let got = pick_full(Pick::Attach, &rpc, (&mut "".as_bytes(), &mut out), None::<Fake>, (&|| NOW, false));
    assert!(matches!(got, Ok(None)));
}

#[test]
fn control_bytes_in_a_daemon_string_reach_no_frame() {
    let evil = "A\x1b[2JB\x1b]0;x\x07C\nD\rE";
    let tasks = json!([{"id": "aa1", "short_id": "a\x1b[2Ja", "title": evil, "slug": evil, "lifecycle": "open",
        "turn": "ID\x07LE", "runtime": "LIVE\n", "tmux_alive": true, "updated_at": "2026-01-01T00:00:00Z"}]);
    assert_eq!(item(&tasks[0], NOW).title, "ABC DE");
    assert_eq!(item(&tasks[0], NOW).short_id, "aa");
    let rpc = |method: &str, _: &Value| -> Result<Value, Failure> {
        match method {
            "task.list" => Ok(json!({ "tasks": tasks })),
            _ => Ok(json!({"turns": 1, "task_path": "", "created_at": "1970-01-01T00:00:00Z"})),
        }
    };
    // no-mut: the fake records the frames
    let mut fake =
        Fake::new(vec![Ev::Bytes(b"\x12"), Ev::Bytes(b"\x03"), Ev::Bytes(b"\x04"), Ev::Bytes(b"n"), Ev::Bytes(b"\r")]);
    // no-mut: the picker writes here
    let mut out: Vec<u8> = Vec::new();
    let io = (&mut "".as_bytes(), &mut out);
    let got = pick_full(Pick::Attach, &rpc, io, Some(&mut fake), (&|| NOW, false));
    assert_eq!(id_of(got).as_deref(), Some("aa1"));
    let text = fake.text();
    assert!(text.matches("ABC DE").count() >= 3, "{text:?}");
    for bad in ["\x07", "]0;x", "C\nD", "D\rE", "ID\x07"] {
        assert!(!text.contains(bad), "{bad:?} in {text:?}");
    }
}
