use super::*;
use crate::picker::state::{Deep, DeepRows};
use crate::picker::testkit::{NOW, many, two};

const SNIP: &str = "x \x01alloc\x02ation y";

fn deep() -> State {
    State::new("Pick", many(3), true).with_query("alloc".to_owned()).with_deep(Deep {
        on: true,
        searching: false,
        status: "1 hit".to_owned(),
        rows: Some(DeepRows { visible: vec![1], snippets: vec![SNIP.to_owned()] }),
    })
}

// Goldens below come from a throwaway script, a transliteration of Go renderTaskList.

#[test]
fn normal_list_color() {
    let state = State::new("Attach task?", two(), true);
    let want = "\x1b[H\x1b[2K\x1b[2m╭─ Attach task? ─────────────────────────── 1 of 2 · open ─╮\x1b[0m\r\n\x1b[2K│ >                                                        │\r\n\x1b[2K\x1b[2m╰──────────────────────────────────────────────────────────╯\x1b[0m\r\n\x1b[2K\x1b[1m\x1b[36m❯ \x1b[0m\x1b[1mAcmeCo callback query guard\x1b[0m\r\n\x1b[2K\x1b[2m  a1b2c3 · IDLE · LIVE · 30s\x1b[0m\r\n\x1b[2K  Orchard merge\r\n\x1b[2K\x1b[2m  g7h8i9 · IDLE · GONE · 1h\x1b[0m\r\n\x1b[2K\x1b[2m  Ctrl+F deep search · Ctrl+A all · Space preview · Ctrl+R …\x1b[0m\x1b[J";
    assert_eq!(render(&state, (60, 24), true, NOW), want);
}

#[test]
fn normal_list_no_color() {
    let state = State::new("Attach task?", two(), true).with_cursor(1, true);
    let want = "\x1b[H\x1b[2K╭─ Attach task? ─────────────────────────── 2 of 2 · open ─╮\r\n\x1b[2K│ >                                                        │\r\n\x1b[2K╰──────────────────────────────────────────────────────────╯\r\n\x1b[2K  AcmeCo callback query guard\r\n\x1b[2K  a1b2c3 · IDLE · LIVE · 30s\r\n\x1b[2K❯ Orchard merge\r\n\x1b[2K  g7h8i9 · IDLE · GONE · 1h\r\n\x1b[2K  Ctrl+F deep search · Ctrl+A all · Space preview · Ctrl+R …\x1b[J";
    assert_eq!(render(&state, (60, 24), false, NOW), want);
}

#[test]
fn empty_filtered_list() {
    let state = State::new("Attach task?", two(), true).with_query("zzz".to_owned());
    let want = "\x1b[H\x1b[2K\x1b[1m\x1b[97m╭─ Attach task? ─────── 0 of 0 · open ─╮\x1b[0m\r\n\x1b[2K\x1b[1m\x1b[97m│ > zzz                                │\x1b[0m\r\n\x1b[2K\x1b[1m\x1b[97m╰──────────────────────────────────────╯\x1b[0m\r\n\x1b[2K\x1b[2m  no matches\x1b[0m\r\n\x1b[2K\x1b[2m  Type to search titles · Ctrl+F deep s…\x1b[0m\x1b[J";
    assert_eq!(render(&state, (40, 24), true, NOW), want);
}

#[test]
fn narrow_terminal_uses_min_width() {
    let state = State::new("Attach task?", two(), true);
    let want = "\x1b[H\x1b[2K\x1b[2m╭─ Attach task? ─────── 1 of 2 · open ─╮\x1b[0m\r\n\x1b[2K│ >                                    │\r\n\x1b[2K\x1b[2m╰──────────────────────────────────────╯\x1b[0m\r\n\x1b[2K\x1b[1m\x1b[36m❯ \x1b[0m\x1b[1mAcmeCo callback query guard\x1b[0m\r\n\x1b[2K\x1b[2m  a1b2c3 · IDLE · LIVE · 30s\x1b[0m\r\n\x1b[2K  Orchard merge\r\n\x1b[2K\x1b[2m  g7h8i9 · IDLE · GONE · 1h\x1b[0m\r\n\x1b[2K\x1b[2m  Ctrl+F deep search · Ctrl+A all · Spa…\x1b[0m\x1b[J";
    assert_eq!(render(&state, (20, 24), true, NOW), want);
}

#[test]
fn tiny_terminal_10_by_3() {
    let state = State::new("Attach task?", two(), true);
    let want = "\x1b[H\x1b[2K╭─ Attach task? ─────── 1 of 2 · open ─╮\r\n\x1b[2K│ >                                    │\r\n\x1b[2K╰──────────────────────────────────────╯\r\n\x1b[2K❯ AcmeCo callback query guard\r\n\x1b[2K  a1b2c3 · IDLE · LIVE · 30s\x1b[J";
    assert_eq!(render(&state, (10, 3), false, NOW), want);
}

#[test]
fn size_zero_is_80_by_24() {
    let state = State::new("Attach task?", two(), true);
    let want = "\x1b[H\x1b[2K\x1b[2m╭─ Attach task? ─────────────────────────────────────────────── 1 of 2 · open ─╮\x1b[0m\r\n\x1b[2K│ >                                                                            │\r\n\x1b[2K\x1b[2m╰──────────────────────────────────────────────────────────────────────────────╯\x1b[0m\r\n\x1b[2K\x1b[1m\x1b[36m❯ \x1b[0m\x1b[1mAcmeCo callback query guard\x1b[0m\r\n\x1b[2K\x1b[2m  a1b2c3 · IDLE · LIVE · 30s\x1b[0m\r\n\x1b[2K  Orchard merge\r\n\x1b[2K\x1b[2m  g7h8i9 · IDLE · GONE · 1h\x1b[0m\r\n\x1b[2K\x1b[2m  Ctrl+F deep search · Ctrl+A all · Space preview · Ctrl+R rename · Ctrl+D dele…\x1b[0m\x1b[J";
    assert_eq!(render(&state, (0, 0), true, NOW), want);
}

#[test]
fn long_list_top() {
    let state = State::new("Pick", many(12), true);
    let want = "\x1b[H\x1b[2K╭─ Pick ────────────── 1 of 12 · open ─╮\r\n\x1b[2K│ >                                    │\r\n\x1b[2K╰──────────────────────────────────────╯\r\n\x1b[2K❯ Task 01\r\n\x1b[2K  s00001 · IDLE · PAUSED · 1m\r\n\x1b[2K  Task 02\r\n\x1b[2K  s00002 · IDLE · PAUSED · 2m\r\n\x1b[2K  Task 03\r\n\x1b[2K  s00003 · IDLE · PAUSED · 3m\r\n\x1b[2K  Ctrl+F deep search · Ctrl+A all · Spa…\x1b[J";
    assert_eq!(render(&state, (40, 11), false, NOW), want);
}

#[test]
fn long_list_middle() {
    let state = State::new("Pick", many(12), true).with_cursor(6, true);
    let want = "\x1b[H\x1b[2K╭─ Pick ────────────── 7 of 12 · open ─╮\r\n\x1b[2K│ >                                    │\r\n\x1b[2K╰──────────────────────────────────────╯\r\n\x1b[2K  Task 06\r\n\x1b[2K  s00006 · IDLE · PAUSED · 6m\r\n\x1b[2K❯ Task 07\r\n\x1b[2K  s00007 · IDLE · PAUSED · 7m\r\n\x1b[2K  Task 08\r\n\x1b[2K  s00008 · IDLE · PAUSED · 8m\r\n\x1b[2K  Ctrl+F deep search · Ctrl+A all · Spa…\x1b[J";
    assert_eq!(render(&state, (40, 11), false, NOW), want);
}

#[test]
fn long_list_bottom() {
    let state = State::new("Pick", many(12), true).with_cursor(11, true);
    let want = "\x1b[H\x1b[2K╭─ Pick ───────────── 12 of 12 · open ─╮\r\n\x1b[2K│ >                                    │\r\n\x1b[2K╰──────────────────────────────────────╯\r\n\x1b[2K  Task 10\r\n\x1b[2K  s00010 · IDLE · PAUSED · 10m\r\n\x1b[2K  Task 11\r\n\x1b[2K  s00011 · IDLE · PAUSED · 11m\r\n\x1b[2K❯ Task 12\r\n\x1b[2K  s00012 · IDLE · PAUSED · 12m\r\n\x1b[2K  Ctrl+F deep search · Ctrl+A all · Spa…\x1b[J";
    assert_eq!(render(&state, (40, 11), false, NOW), want);
}

#[test]
fn long_list_color_on_middle() {
    let state = State::new("Pick", many(12), true).with_cursor(6, true);
    let want = "\x1b[H\x1b[2K\x1b[2m╭─ Pick ────────────── 7 of 12 · open ─╮\x1b[0m\r\n\x1b[2K│ >                                    │\r\n\x1b[2K\x1b[2m╰──────────────────────────────────────╯\x1b[0m\r\n\x1b[2K  Task 06\r\n\x1b[2K\x1b[2m  s00006 · IDLE · PAUSED · 6m\x1b[0m\r\n\x1b[2K\x1b[1m\x1b[36m❯ \x1b[0m\x1b[1mTask 07\x1b[0m\r\n\x1b[2K\x1b[2m  s00007 · IDLE · PAUSED · 7m\x1b[0m\r\n\x1b[2K  Task 08\r\n\x1b[2K\x1b[2m  s00008 · IDLE · PAUSED · 8m\x1b[0m\r\n\x1b[2K\x1b[2m  Ctrl+F deep search · Ctrl+A all · Spa…\x1b[0m\x1b[J";
    assert_eq!(render(&state, (40, 11), true, NOW), want);
}

#[test]
fn highlighted_match_color() {
    let state = deep();
    let want = "\x1b[H\x1b[2K\x1b[1m\x1b[97m╭─ Pick ──────────────────────────── 1 of 1 · open · deep ─╮\x1b[0m\r\n\x1b[2K\x1b[1m\x1b[97m│ > alloc                                                  │\x1b[0m\r\n\x1b[2K\x1b[1m\x1b[97m╰──────────────────────────────────────────────────────────╯\x1b[0m\r\n\x1b[2K\x1b[1m\x1b[36m❯ \x1b[0m\x1b[1mTask 02\x1b[0m\r\n\x1b[2K\x1b[2m  s00002 · \x1b[0m\x1b[2mx \x1b[0m\x1b[1m\x1b[33malloc\x1b[0m\x1b[2mation y\x1b[0m\r\n\x1b[2K\x1b[2m  1 hit · Type to search contents · Ctrl+F title filter · E…\x1b[0m\x1b[J";
    assert_eq!(render(&state, (60, 24), true, NOW), want);
}

#[test]
fn highlighted_match_no_color() {
    let state = deep();
    let want = "\x1b[H\x1b[2K╭─ Pick ──────────────────────────── 1 of 1 · open · deep ─╮\r\n\x1b[2K│ > alloc                                                  │\r\n\x1b[2K╰──────────────────────────────────────────────────────────╯\r\n\x1b[2K❯ Task 02\r\n\x1b[2K  s00002 · x allocation y\r\n\x1b[2K  1 hit · Type to search contents · Ctrl+F title filter · E…\x1b[J";
    assert_eq!(render(&state, (60, 24), false, NOW), want);
}

#[test]
fn thirty_tasks_at_80_by_24_use_fewer_than_24_line_breaks() {
    let state = State::new("Attach task?", many(30), true);
    let frame = render(&state, (80, 24), true, NOW);
    assert!(frame.matches("\r\n").count() < 24);
    assert!(!frame.ends_with("\r\n"));
}

#[test]
fn no_color_frame_holds_only_cursor_and_clear_codes() {
    let state = State::new("Attach task?", many(30), true);
    let frame = render(&state, (80, 24), false, NOW);
    let stripped = frame.replace("\x1b[H", "").replace("\x1b[2K", "").replace("\x1b[J", "");
    assert!(!stripped.contains('\x1b'));
    assert!(frame.starts_with("\x1b[H") && frame.ends_with("\x1b[J"));
}

#[test]
fn every_frame_line_starts_with_erase_line() {
    let frame = render(&State::new("P", many(5), true), (80, 24), true, NOW);
    let body = frame.trim_start_matches("\x1b[H").trim_end_matches("\x1b[J");
    assert!(body.split("\r\n").all(|l| l.starts_with("\x1b[2K")));
}

#[test]
fn header_says_all_after_one_scope_toggle() {
    let state = State::new("P", two(), true).with_scope_toggled();
    assert!(render(&state, (80, 24), false, NOW).contains("1 of 2 · all"));
}

#[test]
fn empty_task_list_shows_no_matches_and_no_rows() {
    let frame = render(&State::new("P", Vec::new(), true), (80, 24), false, NOW);
    assert!(frame.contains("0 of 0 · open") && frame.contains("  no matches"));
}

#[test]
fn deep_status_lines() {
    let none = Deep { on: true, searching: true, ..Deep::default() };
    let s = State::new("P", Vec::new(), true).with_deep(none);
    assert!(render(&s, (80, 24), false, NOW).contains("  searching..."));
    let s =
        State::new("P", Vec::new(), true).with_query("zz".to_owned()).with_deep(Deep { on: true, ..Deep::default() });
    assert!(render(&s, (80, 24), false, NOW).contains("  no match in any task's turns or documents"));
}

#[test]
fn long_title_is_cut_to_the_width() {
    let long = "w".repeat(200);
    let s = State::new("P", vec![crate::picker::testkit::item(&long, "abcdef", "PAUSED", false, 5)], true);
    let frame = render(&s, (50, 24), false, NOW);
    assert!(frame.contains(&format!("❯ {}…", "w".repeat(45))));
}

#[test]
fn zero_and_huge_sizes_do_not_panic() {
    let s = State::new("P", many(40), true).with_cursor(39, true);
    for size in [(0, 0), (1, 1), (0, 5), (5, 0), (u16::MAX, u16::MAX), (3, 2)] {
        assert!(render(&s, size, true, NOW).starts_with("\x1b[H"));
    }
}
