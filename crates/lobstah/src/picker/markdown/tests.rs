use super::*;
use serde_json::json;

fn texts(lines: &[Line]) -> Vec<&str> {
    lines.iter().map(|l| l.text.as_str()).collect()
}

#[test]
fn escape_strip_removes_osc_csi_and_bare_cr() {
    let dirty = "a\x1b]0;x\x07b\x1b[2Jc\rd\x1b]0;y\x1b\\e\x07f\u{9b}g\ttab\nok";
    assert_eq!(strip_controls(dirty), "abcdefg\ttab\nok");
}

#[test]
fn history_strips_every_text() {
    let v = json!({"turns":[{"started_at":"2026-12-13T15:04:05Z","prompt":"p\x1b[2J","reply":"r\x1b]0;x\x07"}],"pane":"z\rq"});
    let h = History::from_value(&v);
    assert_eq!((h.turns[0].prompt.as_str(), h.turns[0].reply.as_str(), h.pane.as_str()), ("p", "r", "zq"));
}

#[test]
fn wrap_word_hard_and_tiny() {
    assert_eq!(wrap("aaaa bbbb cccc", 9, true), ["aaaa bbbb", "cccc"]);
    assert_eq!(wrap("abcdefghij", 4, false), ["abcd", "efgh", "ij"]);
    assert_eq!(wrap("", 0, true), [""]);
    assert_eq!(wrap("abcdef", 0, true), ["abcd", "ef"]);
}

#[test]
fn b7_criterion_10_prompt_fills_the_whole_width() {
    let h =
        History { turns: vec![Turn { prompt: "hello world again".into(), ..Turn::default() }], ..History::default() };
    let rows = history_lines(&h, 12);
    assert!(rows.iter().filter(|l| l.kind == Kind::Prompt).all(|l| l.text.chars().count() == 12));
    assert_eq!(rows[0].text, "❯ hello     ");
}

#[test]
fn b7_criterion_9_markdown_fences_headings_and_wrap() {
    let h = History {
        turns: vec![Turn { reply: "# Title\nsome text\n```rs\nlet x = 1;\n```\n\n".into(), ..Turn::default() }],
        ..History::default()
    };
    let rows = history_lines(&h, 40);
    assert_eq!(texts(&rows), ["● Title", "  some text", "  let x = 1;"]);
    assert_eq!(rows[0].kind, Kind::Heading);
    assert_eq!(rows[2].kind, Kind::Code);
}

#[test]
fn truncated_note_failed_mark_and_time() {
    let h = History {
        turns: vec![Turn {
            started_at: "2026-12-13T15:04:05Z".into(),
            prompt: "q".into(),
            failed: true,
            ..Turn::default()
        }],
        truncated: true,
        ..History::default()
    };
    let rows = history_lines(&h, 30);
    let t = texts(&rows);
    assert_eq!((t[0], t[1], t[2]), ("(older turns not shown)", "", "✻ 2026-12-13 15:04 UTC"));
    assert_eq!(t.last().copied(), Some("(no reply: the turn did not finish)"));
}

#[test]
fn pane_lines_drop_trailing_blanks_and_keep_one() {
    assert_eq!(texts(&pane_lines("a\nb\n\n\n", 10)), ["a", "b"]);
    assert_eq!(texts(&pane_lines("\n\n", 10)), [""]);
}
