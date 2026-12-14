use super::*;
use crate::picker::markdown::Turn;

fn hist(n: usize) -> Source {
    let reply = (0..n).map(|i| format!("line {i}")).collect::<Vec<_>>().join("\n");
    Source::History(History { turns: vec![Turn { reply, ..Turn::default() }], ..History::default() })
}

fn pane(src: Source) -> Preview {
    Preview::new("My task", "ab12cd", src)
}

fn press(p: Preview, keys: &[Key], size: (u16, u16)) -> (Preview, Flow) {
    keys.iter().fold((p, Flow::Stay), |(p, _), k| step(p, k, size))
}

fn text(s: &str) -> Key {
    Key::Text(s.to_owned())
}

const S: (u16, u16) = (80, 24);

#[test]
fn b7_criterion_3_page_and_bottom_start() {
    let p = pane(hist(60));
    assert_eq!(lines(&p, 80).len(), 60);
    assert_eq!(page_of(S), 18);
    assert!(frame(&p, S, false).contains("(43-60 of 60)"));
    let (p, _) = press(p, &[Key::PageUp, Key::PageDown], S);
    assert!(frame(&p, S, false).contains("(43-60 of 60)"));
}

#[test]
fn scroll_stops_at_both_ends() {
    let (p, _) = press(pane(hist(60)), &[Key::Home, Key::Up, Key::Up], S);
    assert_eq!(p.top, 0);
    let (p, _) = press(p, &[Key::End, Key::Down, Key::PageDown], S);
    assert_eq!(p.top, 42);
    let (p, _) = press(p, &[Key::PageUp], S);
    assert_eq!(p.top, 42 - 17);
}

#[test]
fn b7_criterion_4_frame_shape() {
    let f = frame(&pane(hist(5)), S, true);
    assert!(f.starts_with("\x1b[?2026h\x1b[?7l") && f.ends_with("\x1b[J\x1b[?7h\x1b[?2026l"));
    assert!(f.contains("\x1b[1;1H") && !f.contains('\n') && !f.contains("\x1b[2J"));
}

#[test]
fn b7_criterion_5_header_pads_to_one_short_of_width() {
    let h = header("My task", "ab12cd", 30, false);
    assert_eq!(h, format!("  My task{}ab12cd", " ".repeat(14)));
    assert_eq!(h.chars().count(), 29);
}

#[test]
fn b7_criterion_6_long_title_is_cut_and_id_stays() {
    let h = header("A very long title that cannot fit here", "ab12cd", 30, false);
    assert!(h.contains('…') && h.ends_with("ab12cd") && h.chars().count() == 29);
}

#[test]
fn b7_criterion_7_match_starts_case_rules() {
    assert_eq!(match_starts("Foo foo", "foo"), [0, 4]);
    assert_eq!(match_starts("Foo foo", "Foo"), [0]);
    assert_eq!(match_starts("aaaa", "aa"), [0, 2]);
}

#[test]
fn search_hit_and_miss() {
    let (p, _) = press(pane(hist(60)), &[Key::Home, text("/"), text("line 30"), Key::Enter], S);
    assert!(p.status.contains("1/1"), "{}", p.status);
    assert_eq!(p.top, 30);
    let (p, _) = press(pane(hist(60)), &[text("/"), text("zzz"), Key::Enter], S);
    assert_eq!(p.status, "not found: zzz");
    assert!(frame(&p, S, false).contains("not found: zzz"));
}

#[test]
fn b7_criterion_8_jump_wraps_and_n_big_n_go_both_ways() {
    let (p, _) = press(pane(hist(60)), &[Key::Home, text("/"), text("line 1"), Key::Enter], S);
    let first = p.top;
    let (p, _) = press(p, &[text("n")], S);
    assert!(p.top > first);
    let (p, _) = press(p, &[text("N")], S);
    assert_eq!(p.top, first);
    let (p, _) = press(p, &[text("N")], S);
    assert!(p.status.contains("(wrapped)"), "{}", p.status);
}

#[test]
fn search_prompt_edits_and_leaves() {
    let (p, _) = press(pane(hist(5)), &[text("/"), text("ab"), Key::Backspace, Key::CtrlU, text("x")], S);
    assert!(frame(&p, S, false).contains("/x"));
    let (p, flow) = press(p, &[Key::Esc], S);
    assert_eq!((p.input.is_none(), flow), (true, Flow::Stay));
    let (p, _) = press(p, &[text("?")], S);
    let (p, _) = press(p, &[Key::Backspace], S);
    assert!(p.input.is_none());
}

#[test]
fn hits_are_marked_in_reverse_video() {
    let (p, _) = press(pane(hist(3)), &[text("/"), text("line 1"), Key::Enter], S);
    assert!(frame(&p, S, false).contains("\x1b[7mline 1\x1b[0m"));
}

#[test]
fn close_keys_and_resume() {
    for k in [Key::Esc, Key::CtrlC, text(" ")] {
        assert_eq!(press(pane(hist(3)), &[k], S).1, Flow::Back);
    }
    assert_eq!(press(pane(hist(3)), &[Key::Enter], S).1, Flow::Resume);
}

#[test]
fn empty_history_and_error_messages() {
    let f = frame(&pane(Source::History(History::default())), S, false);
    assert!(f.contains("No history for this task yet."));
    let f = frame(&pane(Source::Message("could not load the history: boom".into())), S, false);
    assert!(f.contains("boom"));
}

#[test]
fn history_with_a_pane_shows_the_live_pane_block() {
    let h = History {
        turns: vec![Turn { prompt: "q".into(), ..Turn::default() }],
        pane: "tmux text".into(),
        ..History::default()
    };
    let f = frame(&pane(Source::History(h)), S, false);
    assert!(f.contains("live pane") && f.contains("tmux text"));
}

#[test]
fn frames_at_narrow_and_zero_sizes_do_not_panic() {
    for size in [(20, 10), (4, 3), (1, 1), (0, 0), (200, 2)] {
        let p = pane(hist(30));
        let f = frame(&p, size, true);
        assert!(f.starts_with("\x1b[?2026h") && !f.contains('\n'));
        let _ = press(p, &[Key::PageDown, Key::End, text("/"), text("l"), Key::Enter, text("n"), Key::PageUp], size);
    }
}
