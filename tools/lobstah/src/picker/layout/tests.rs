use super::*;

#[test]
fn top_border_is_exactly_the_width() {
    let b = top_border(40, "Attach task?", "3 15 · open");
    assert_eq!(b.chars().count(), 40);
    assert!(b.starts_with("╭─ ") && b.ends_with(" ─╮"));
}

#[test]
fn top_border_keeps_the_width_for_a_1000_rune_label() {
    for w in [40, 41, 80, 200] {
        let b = top_border(w, "Attach task?", &"r".repeat(1000));
        assert_eq!(b.chars().count(), w);
        assert!(b.contains('─'));
        let b = top_border(w, &"l".repeat(1000), "1 of 2 · open");
        assert_eq!(b.chars().count(), w);
    }
}

#[test]
fn top_border_without_a_right_label() {
    assert_eq!(top_border(10, "ab", ""), "╭─ ab ───╮");
}

#[test]
fn borders_and_box_line() {
    assert_eq!(bottom_border(6), "╰────╯");
    assert_eq!(box_line(10, "> ab"), "│ > ab   │");
    assert_eq!(box_line(10, "> abcdefghij"), "│ > abcd │");
}

#[test]
fn picker_layout_table() {
    let rows = [
        ((24, 5), (5, true)),
        ((24, 0), (10, true)),
        ((3, 9), (1, false)),
        ((5, 9), (1, false)),
        ((6, 9), (1, true)),
        ((7, 9), (1, true)),
        ((8, 9), (2, true)),
        ((0, 99), (10, true)),
        ((11, 12), (3, true)),
        ((2, 0), (1, false)),
    ];
    for ((r, n), want) in rows {
        assert_eq!(picker_layout(r, n), want, "rows {r}, results {n}");
    }
}

#[test]
fn window_start_table() {
    let rows = [((0, 3, 12), 0), ((6, 3, 12), 5), ((11, 3, 12), 9), ((2, 5, 5), 0), ((4, 0, 9), 0), ((99, 3, 12), 9)];
    for ((c, m, t), want) in rows {
        assert_eq!(window_start(c, m, t), want, "cursor {c}, max {m}, total {t}");
    }
}

#[test]
fn the_cursor_is_always_inside_the_window() {
    for total in 1..30 {
        for max in 1..8 {
            for cursor in 0..total {
                let s = window_start(cursor, max, total);
                assert!(s <= cursor && cursor < s + max.min(total), "cursor {cursor}, max {max}, total {total}");
                assert!(s + max.min(total) <= total);
            }
        }
    }
}

#[test]
fn width_rules() {
    assert_eq!([picker_width(0), picker_width(10), picker_width(40), picker_width(120)], [80, 40, 40, 120]);
}

#[test]
fn layout_never_panics_and_stays_in_range() {
    for cols in [0, 1, 39, 40, 80, u16::MAX] {
        for rows in [0, 1, 2, 3, 4, 5, 24, u16::MAX] {
            for results in [0, 1, 7] {
                let l = layout((cols, rows), results, 99);
                assert!(l.width >= MIN_WIDTH && l.title_max >= 1 && l.end <= results && l.start <= l.end.max(l.start));
            }
        }
    }
}

#[test]
fn preview_room_rule() {
    assert!(preview_fits((100, 12)));
    assert!(!preview_fits((99, 12)) && !preview_fits((100, 11)) && !preview_fits((0, 0)));
}
