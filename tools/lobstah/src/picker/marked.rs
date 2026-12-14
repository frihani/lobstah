//! Search snippets with match markers: `\x01` opens a hit and `\x02` closes it (SPEC B6).

use super::text::{BOLD, YELLOW, styled};

/// Opens a matched term in a snippet.
pub const OPEN: char = '\x01';
/// Closes a matched term in a snippet.
pub const CLOSE: char = '\x02';

/// A run of snippet text: a match, or the text around one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Span {
    pub text: String,
    pub hit: bool,
}

fn span(text: &str, hit: bool) -> Span {
    Span { text: text.to_owned(), hit }
}

/// Splits a snippet on the markers. An unclosed marker runs to the end of the text. Empty spans are skipped.
#[must_use]
pub fn parse_marked(s: &str) -> Vec<Span> {
    let mut spans = Vec::new(); // no-mut: filled by the loop
    let mut rest = s; // no-mut: the loop walks the text
    let mut hit = false; // no-mut: flips at each marker
    while !rest.is_empty() {
        let marker = if hit { CLOSE } else { OPEN };
        let Some(i) = rest.find(marker) else {
            spans.push(span(rest, hit));
            break;
        };
        if i > 0 {
            spans.push(span(rest.get(..i).unwrap_or_default(), hit));
        }
        rest = rest.get(i + marker.len_utf8()..).unwrap_or_default();
        hit = !hit;
    }
    spans
}

/// The snippet text without the markers.
#[must_use]
pub fn strip_marked(s: &str) -> String {
    parse_marked(s).into_iter().map(|sp| sp.text).collect()
}

/// Keeps the first `n` runes across the spans. When something is cut, the last of the `n` is `…`, as a plain span.
#[must_use]
pub fn clip_spans(spans: Vec<Span>, n: usize) -> Vec<Span> {
    let total: usize = spans.iter().map(|sp| sp.text.chars().count()).sum();
    if total <= n {
        return spans;
    }
    let mut keep = n.saturating_sub(1); // no-mut: counts down
    let mut out = Vec::new(); // no-mut: filled by the loop
    for sp in spans {
        let len = sp.text.chars().count();
        if len >= keep {
            if keep > 0 {
                out.push(Span { text: sp.text.chars().take(keep).collect(), hit: sp.hit });
            }
            break;
        }
        out.push(sp);
        keep -= len;
    }
    out.push(span("…", false));
    out
}

/// Draws a snippet with each match in bold yellow. Other text takes `base`. `max_runes` caps the visible text,
/// never the markers or codes. Zero means no cap. With `color` off the result is plain text.
#[must_use]
pub fn render_marked(s: &str, max_runes: usize, base: &[&str], color: bool) -> String {
    let spans = parse_marked(s);
    let spans = if max_runes > 0 { clip_spans(spans, max_runes) } else { spans };
    spans
        .iter()
        .map(|sp| if sp.hit { styled(&sp.text, &[BOLD, YELLOW], color) } else { styled(&sp.text, base, color) })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sp(text: &str, hit: bool) -> Span {
        span(text, hit)
    }

    #[test]
    fn parse_splits_on_markers() {
        assert_eq!(parse_marked("a\x01b\x02c"), vec![sp("a", false), sp("b", true), sp("c", false)]);
        assert_eq!(parse_marked("plain"), vec![sp("plain", false)]);
        assert_eq!(parse_marked(""), vec![]);
    }

    #[test]
    fn an_unclosed_marker_runs_to_the_end() {
        assert_eq!(parse_marked("a\x01bc"), vec![sp("a", false), sp("bc", true)]);
    }

    #[test]
    fn empty_spans_are_skipped() {
        assert_eq!(parse_marked("\x01\x02ab\x01\x02"), vec![sp("ab", false)]);
        assert_eq!(parse_marked("\x01x\x02\x01y\x02"), vec![sp("x", true), sp("y", true)]);
    }

    #[test]
    fn strip_keeps_the_text() {
        assert_eq!(strip_marked("a\x01b\x02c\x01d"), "abcd");
        assert_eq!(strip_marked("héllo \x01wörld\x02"), "héllo wörld");
    }

    #[test]
    fn a_hit_renders_bold_yellow() {
        // Go also resets after plain text when `base` is empty, so the check is a substring.
        assert!(render_marked("a \x01allocation\x02", 0, &[], true).contains("\x1b[1m\x1b[33mallocation\x1b[0m"));
    }

    #[test]
    fn base_styles_wrap_the_text_around_a_hit() {
        let want = "\x1b[2mx \x1b[0m\x1b[1m\x1b[33mhit\x1b[0m";
        assert_eq!(render_marked("x \x01hit\x02", 0, &["\x1b[2m"], true), want);
    }

    #[test]
    fn a_cut_gives_n_visible_runes_ending_in_an_ellipsis() {
        let out = render_marked("alpha \x01allocation\x02 of the budget", 8, &[], false);
        assert_eq!(out, "alpha a…");
        assert_eq!(out.chars().count(), 8);
        let cut_hit = render_marked("ab \x01allocation\x02 tail", 8, &[], true);
        assert!(cut_hit.contains("\x1b[1m\x1b[33mallo\x1b[0m…"), "{cut_hit:?}");
        assert!(!cut_hit.contains('\x01') && !cut_hit.contains('\x02'));
    }

    #[test]
    fn clip_boundaries() {
        let spans = vec![sp("ab", false), sp("cd", true)];
        assert_eq!(clip_spans(spans.clone(), 4), spans);
        assert_eq!(clip_spans(spans.clone(), 3), vec![sp("ab", false), sp("…", false)]);
        assert_eq!(clip_spans(spans.clone(), 1), vec![sp("…", false)]);
        assert_eq!(clip_spans(spans.clone(), 0), vec![sp("…", false)]);
        assert_eq!(clip_spans(spans, 2), vec![sp("a", false), sp("…", false)]);
    }

    #[test]
    fn no_escape_code_without_color() {
        let out = render_marked("a\x01b\x02c", 0, &["\x1b[2m"], false);
        assert_eq!(out, "abc");
    }

    #[test]
    fn a_cut_counts_runes_not_bytes() {
        assert_eq!(render_marked("日本語のテキスト", 4, &[], false), "日本語…");
    }
}
