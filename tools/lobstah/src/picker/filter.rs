//! Type-to-filter (SPEC B3). Pure: no terminal, no clock.

/// Which tasks the picker shows. `Open` keeps the input order. The other two sort by activity, newest first.
/// This folds the two Go flags (`scopeAll`, `includeDone`): scopeAll false with includeDone true is `Open`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    /// Open tasks only, in input order.
    Open,
    /// Open tasks by activity.
    ByActivity,
    /// Open, done and archived tasks by activity.
    ByActivityWithDone,
}

/// The fields of one task the filter reads.
#[derive(Clone, Copy, Debug)]
pub struct Fields<'a> {
    pub title: &'a str,
    pub slug: &'a str,
    pub short_id: &'a str,
    pub lifecycle: &'a str,
    /// The activity time (`updated_at`, RFC 3339 UTC, so text order is time order).
    pub updated_at: &'a str,
}

/// True when a task of this lifecycle is shown in the scope.
#[must_use]
pub fn in_scope(lifecycle: &str, scope: Scope) -> bool {
    lifecycle == "open" || scope == Scope::ByActivityWithDone
}

/// The tasks in scope whose title, slug and short id hold every query term, case folded.
/// An empty query keeps all. `Open` keeps the input order, the others sort newest activity first (stable).
#[must_use]
pub fn filter_tasks<'a, T>(tasks: &'a [T], fields: impl Fn(&T) -> Fields<'_>, query: &str, scope: Scope) -> Vec<&'a T> {
    let lowered = query.to_lowercase();
    let terms: Vec<&str> = lowered.split_whitespace().collect();
    let mut out: Vec<&T> = tasks // no-mut: sorted below
        .iter()
        .filter(|t| {
            let f = fields(t);
            let hay = format!("{} {} {}", f.title, f.slug, f.short_id).to_lowercase();
            in_scope(f.lifecycle, scope) && terms.iter().all(|term| hay.contains(term))
        })
        .collect();
    if scope != Scope::Open {
        out.sort_by(|a, b| fields(b).updated_at.cmp(fields(a).updated_at));
    }
    out
}

/// The query after typed bytes. Printable text (including UTF-8) is added. Control bytes and bad UTF-8 are dropped.
#[must_use]
pub fn type_into(query: &str, bytes: &[u8]) -> String {
    let typed = String::from_utf8_lossy(bytes);
    let kept = typed.chars().filter(|c| !c.is_control() && *c != char::REPLACEMENT_CHARACTER);
    query.chars().chain(kept).collect()
}

/// The query without its last rune. `None` for an empty query, so the caller skips the redraw.
#[must_use]
pub fn backspace(query: &str) -> Option<String> {
    let mut chars = query.chars(); // no-mut: next_back needs &mut
    chars.next_back().map(|_| chars.as_str().to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct T {
        title: &'static str,
        slug: &'static str,
        short: &'static str,
        life: &'static str,
        at: &'static str,
    }

    fn f(t: &T) -> Fields<'_> {
        Fields { title: t.title, slug: t.slug, short_id: t.short, lifecycle: t.life, updated_at: t.at }
    }

    fn tasks() -> Vec<T> {
        let t = |title, slug, short, life, at| T { title, slug, short, life, at };
        vec![
            t("AcmeCo callback query guard", "acmeco-callback-guard", "a1b2c3", "open", "2026-01-02T00:00:00Z"),
            t("Window-shade adjustment", "window-shade-adjustment", "d4e5f6", "open", "2026-01-04T00:00:00Z"),
            t("Orchard merge", "orchard-merge", "g7h8i9", "open", "2026-01-03T00:00:00Z"),
            t("Plant bulbs in spring", "plant-bulbs", "j1k2l3", "done", "2026-01-05T00:00:00Z"),
            t("Old harbor sketch", "old-harbor", "m4n5o6", "archived", "2026-01-01T00:00:00Z"),
        ]
    }

    fn shorts(q: &str, scope: Scope) -> Vec<&'static str> {
        let all = tasks();
        filter_tasks(&all, f, q, scope).iter().map(|t| t.short).collect()
    }

    #[test]
    fn terms_match_in_any_order_and_all_must_hit() {
        assert_eq!(shorts("orchard merge", Scope::Open), ["g7h8i9"]);
        assert_eq!(shorts("merge orchard", Scope::Open), ["g7h8i9"]);
        assert_eq!(shorts("orchard guard", Scope::Open), Vec::<&str>::new());
        let all = [T { title: "cd", slug: "xab", short: "zz", life: "open", at: "" }];
        assert_eq!(filter_tasks(&all, f, "ab cd", Scope::Open).len(), 1);
    }

    #[test]
    fn match_is_case_folded() {
        assert_eq!(shorts("ACMECO", Scope::Open), ["a1b2c3"]);
        assert_eq!(shorts("acmeco", Scope::Open), ["a1b2c3"]);
    }

    #[test]
    fn title_slug_and_short_id_all_match() {
        assert_eq!(shorts("merge", Scope::Open), ["g7h8i9"]);
        assert_eq!(shorts("callback-guard", Scope::Open), ["a1b2c3"]);
        assert_eq!(shorts("g7h8i9", Scope::Open), ["g7h8i9"]);
        assert!(shorts("nonexistent", Scope::Open).is_empty());
    }

    #[test]
    fn empty_query_keeps_scope_and_order() {
        assert_eq!(shorts("", Scope::Open), ["a1b2c3", "d4e5f6", "g7h8i9"]);
        assert_eq!(shorts("   ", Scope::Open), ["a1b2c3", "d4e5f6", "g7h8i9"]);
        assert_eq!(shorts("", Scope::ByActivity), ["d4e5f6", "g7h8i9", "a1b2c3"]);
        assert_eq!(shorts("", Scope::ByActivityWithDone), ["j1k2l3", "d4e5f6", "g7h8i9", "a1b2c3", "m4n5o6"]);
    }

    #[test]
    fn scope_rules() {
        assert!(in_scope("open", Scope::Open));
        assert!(!in_scope("done", Scope::Open));
        assert!(!in_scope("archived", Scope::ByActivity));
        assert!(in_scope("archived", Scope::ByActivityWithDone));
    }

    #[test]
    fn the_sort_is_stable_for_equal_activity() {
        let same = [
            T { title: "a", slug: "a", short: "1", life: "open", at: "t" },
            T { title: "b", slug: "b", short: "2", life: "open", at: "t" },
        ];
        let got: Vec<&str> = filter_tasks(&same, f, "", Scope::ByActivity).iter().map(|t| t.short).collect();
        assert_eq!(got, ["1", "2"]);
    }

    #[test]
    fn utf8_matches_and_folds() {
        let all = [T { title: "Café ÉCLAIR", slug: "x", short: "y", life: "open", at: "" }];
        assert_eq!(filter_tasks(&all, f, "éclair café", Scope::Open).len(), 1);
    }

    #[test]
    fn typing_accepts_utf8_and_drops_controls() {
        assert_eq!(type_into("ab", b"cd"), "abcd");
        assert_eq!(type_into("", "é日".as_bytes()), "é日");
        assert_eq!(type_into("a", b"\x01\x1b\x7fb"), "ab");
        assert_eq!(type_into("a", &[0xE6, 0x97]), "a");
        assert_eq!(type_into("a", b" b"), "a b");
    }

    #[test]
    fn backspace_removes_one_rune_and_skips_empty() {
        assert_eq!(backspace("abc").as_deref(), Some("ab"));
        assert_eq!(backspace("日本").as_deref(), Some("日"));
        assert_eq!(backspace("a").as_deref(), Some(""));
        assert_eq!(backspace(""), None);
    }
}
