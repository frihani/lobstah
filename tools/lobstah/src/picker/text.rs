//! Small text helpers for the picker rows. Pure: the clock and the color switch are arguments.

pub const RESET: &str = "\x1b[0m";
pub const BOLD: &str = "\x1b[1m";
pub const DIM: &str = "\x1b[2m";
pub const YELLOW: &str = "\x1b[33m";

/// Cuts `s` to at most `n` runes. A cut ends in `…`, which takes the last of the `n`.
#[must_use]
pub fn truncate(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        return s.to_owned();
    }
    if n <= 1 {
        return s.chars().take(n).collect();
    }
    let head: String = s.chars().take(n - 1).collect();
    format!("{head}…")
}

/// The age from `since` to `now`, both in epoch seconds: `Ns` under a minute, `Nm` under an hour, `Nh` under a day, else `Nd`.
/// The count is cut, not rounded. A `since` after `now` gives a negative seconds count, as in Go.
#[must_use]
pub fn age(since: i64, now: i64) -> String {
    let d = now.saturating_sub(since);
    match d {
        ..60 => format!("{d}s"),
        60..3600 => format!("{}m", d / 60),
        3600..86400 => format!("{}h", d / 3600),
        _ => format!("{}d", d / 86400),
    }
}

/// The runtime column. `STARTING` or `LIVE` shows `GONE` when tmux has no session, and `*` when a client is attached.
#[must_use]
pub fn runtime_label(runtime: &str, tmux_alive: bool, attached: usize) -> String {
    if !matches!(runtime, "STARTING" | "LIVE") {
        return runtime.to_owned();
    }
    if !tmux_alive {
        return "GONE".to_owned();
    }
    if attached > 0 { format!("{runtime}*") } else { runtime.to_owned() }
}

/// Color is on unless `NO_COLOR` is set and not empty. The caller reads the variable and passes its value.
#[must_use]
pub fn color_enabled(no_color: Option<&str>) -> bool {
    no_color.is_none_or(str::is_empty)
}

/// Wraps `s` in the codes and a reset. An empty `s` or color off gives `s` unchanged.
#[must_use]
pub fn styled(s: &str, codes: &[&str], color: bool) -> String {
    if s.is_empty() || !color {
        return s.to_owned();
    }
    format!("{}{s}{RESET}", codes.concat())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn truncate_at_each_boundary() {
        let rows: [(&str, usize, &str); 12] = [
            ("", 0, ""),
            ("abc", 3, "abc"),
            ("abcd", 3, "ab…"),
            ("abcd", 4, "abcd"),
            ("abcd", 2, "a…"),
            ("abcd", 1, "a"),
            ("abcd", 0, ""),
            ("ab", 5, "ab"),
            ("héllo wörld", 6, "héllo…"),
            ("日本語です", 3, "日本…"),
            ("日本語", 3, "日本語"),
            ("a", 1, "a"),
        ];
        for (s, n, want) in rows {
            assert_eq!(truncate(s, n), want, "{s:?} {n}");
        }
    }

    #[test]
    fn age_at_each_boundary() {
        let rows: [(i64, &str); 13] = [
            (0, "0s"),
            (59, "59s"),
            (60, "1m"),
            (119, "1m"),
            (3599, "59m"),
            (3600, "1h"),
            (7199, "1h"),
            (86399, "23h"),
            (86400, "1d"),
            (172_799, "1d"),
            (172_800, "2d"),
            (86400 * 400, "400d"),
            (-5, "-5s"),
        ];
        for (d, want) in rows {
            assert_eq!(age(1000, 1000 + d), want, "{d}");
        }
    }

    #[test]
    fn runtime_label_rules() {
        assert_eq!(runtime_label("LIVE", false, 3), "GONE");
        assert_eq!(runtime_label("STARTING", false, 0), "GONE");
        assert_eq!(runtime_label("LIVE", true, 1), "LIVE*");
        assert_eq!(runtime_label("STARTING", true, 2), "STARTING*");
        assert_eq!(runtime_label("LIVE", true, 0), "LIVE");
        assert_eq!(runtime_label("PAUSED", false, 4), "PAUSED");
        assert_eq!(runtime_label("NONE", true, 1), "NONE");
    }

    #[test]
    fn color_follows_no_color() {
        assert!(color_enabled(None));
        assert!(color_enabled(Some("")));
        assert!(!color_enabled(Some("1")));
    }

    #[test]
    fn styled_wraps_only_with_color_and_text() {
        assert_eq!(styled("x", &[BOLD, YELLOW], true), "\x1b[1m\x1b[33mx\x1b[0m");
        assert_eq!(styled("x", &[], true), "x\x1b[0m");
        assert_eq!(styled("x", &[BOLD], false), "x");
        assert_eq!(styled("", &[BOLD], true), "");
    }
}
