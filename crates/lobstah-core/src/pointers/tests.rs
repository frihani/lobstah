//! Rules 9 to 23 of PARITY_SPEC A1. Cases marked "Go" come from `internal/app/pointers_test.go`.

use super::*;
use alloc::borrow::ToOwned;
use alloc::string::ToString;

fn s(list: &[&str]) -> Vec<String> {
    list.iter().map(ToString::to_string).collect()
}

fn doc<'a>(title: &'a str, path: &'a str) -> Candidate<'a> {
    Candidate { kind: Kind::Doc, title, path }
}

fn counted(list: &[(&str, u64)]) -> Vec<(String, u64)> {
    list.iter().map(|(t, n)| ((*t).to_owned(), *n)).collect()
}

#[test]
fn rule9_splits_on_non_word_runes() {
    assert_eq!(terms("alpha.beta,gamma/delta;epsilon"), s(&["alpha", "beta", "gamma", "delta", "epsilon"]));
    assert_eq!(terms("ops-1930 and snake_case"), s(&["ops-1930", "snake_case"]));
}

#[test]
fn rule10_trims_and_lowercases() {
    assert_eq!(terms("--Redis__ _PORTAL-"), s(&["redis", "portal"]));
}

#[test]
fn rule10_reads_at_most_eight() {
    let long = "migration ingestion cutover allocation portal warehouse globex umbrella acmeco vexa ".repeat(10);
    assert_eq!(terms(&long).len(), MAX_TERMS);
    let nine = "aaaa bbbb cccc dddd eeee ffff gggg hhhh iiii";
    assert_eq!(terms(nine), s(&["aaaa", "bbbb", "cccc", "dddd", "eeee", "ffff", "gggg", "hhhh"]));
}

#[test]
fn rule11_drops_short_by_bytes() {
    assert_eq!(terms("abc abcd"), s(&["abcd"]));
    // Two letters, four bytes: Go keeps it.
    assert_eq!(terms("éé"), s(&["éé"]));
}

#[test]
fn rule11_drops_repeats() {
    assert_eq!(terms("migration migration MIGRATION migration ingestion"), s(&["migration", "ingestion"]));
}

#[test]
fn rule11_drops_words_without_a_letter() {
    assert_eq!(terms("check 60000 studies 41 1234-5678"), s(&["check", "studies"]));
}

#[test]
fn rule12_drops_stopwords() {
    assert_eq!(terms("please continue with this task from lobstah and claude"), Vec::<String>::new());
    assert_eq!(terms("would should could where which about"), Vec::<String>::new());
}

#[test]
fn go_keeps_topical_words() {
    let got = terms("Review the cache sizing for the harbor website");
    assert_eq!(got, s(&["review", "cache", "sizing", "harbor", "website"]));
}

#[test]
fn go_drops_short_and_grammatical_words() {
    assert!(terms("can you please go and get it for me now").is_empty());
}

#[test]
fn go_keeps_hyphenated_identifiers_whole() {
    assert_eq!(terms("look at ops-1930 and the query-configuration"), s(&["look", "ops-1930", "query-configuration"]));
}

#[test]
fn go_strips_query_syntax() {
    let nasty = "\"unclosed AND (paren OR * wildcard) -- comment; DROP [[link]] {brace}";
    for t in terms(nasty) {
        assert!(!t.contains(['"', '(', ')', '*', ';', '[', ']', '{', '}', ':', '^']), "{t}");
    }
}

#[test]
fn rule13_acceptance2_and_3_thin_prompts_have_no_terms() {
    for p in ["ok", "continue", "yes please", "go on", "", "   ", "thanks!", "ok continue thanks"] {
        assert!(usable_terms(p).is_none(), "{p}");
    }
    assert!(usable_terms("one-shot reminder").is_some());
    assert!(usable_terms("reminder").is_none());
}

#[test]
fn rule15_drops_zero_and_common_terms() {
    let c = counted(&[("zero", 0), ("rare", 3), ("common", 11), ("edge", 10)]);
    assert_eq!(distinctive(&c, 100), Some(s(&["rare", "edge"])));
}

#[test]
fn rule15_empty_index_keeps_nothing() {
    assert_eq!(distinctive(&counted(&[("rare", 1), ("edge", 1)]), 0), None);
}

#[test]
fn rule16_sorts_rarest_first_stable_and_keeps_three() {
    let c = counted(&[("aaaa", 5), ("bbbb", 2), ("cccc", 5), ("dddd", 1), ("eeee", 2)]);
    assert_eq!(distinctive(&c, 100), Some(s(&["dddd", "bbbb", "eeee"])));
    let ties = counted(&[("one1", 4), ("two2", 4), ("tre3", 4), ("for4", 4)]);
    assert_eq!(distinctive(&ties, 100), Some(s(&["one1", "two2", "tre3"])));
}

#[test]
fn rule16_fewer_than_two_gives_none() {
    assert_eq!(distinctive(&counted(&[("rare", 1), ("gone", 0)]), 100), None);
    assert_eq!(distinctive(&[], 100), None);
}

#[test]
fn rule15_ceiling_boundary_table() {
    // Go: int(float64(n) * 0.10), at least 1. Checked against Python floats for n up to 20 million.
    let table = [(0, 1), (1, 1), (9, 1), (10, 1), (19, 1), (20, 2), (99, 9), (100, 10), (101, 10), (1_000, 100)];
    for (size, want) in table {
        assert_eq!(ceiling(size), want, "size {size}");
    }
}

#[test]
fn rule17_quotes_and_joins() {
    assert_eq!(query(&s(&["one-shot", "pointer"])), "\"one-shot\" AND \"pointer\"");
    assert_eq!(query(&s(&["solo"])), "\"solo\"");
    assert_eq!(query(&[]), "");
}

#[test]
fn go_terms_are_quoted_as_phrases() {
    assert_eq!(query(&s(&["one-shot", "ops-1930", "vexa"])), "\"one-shot\" AND \"ops-1930\" AND \"vexa\"");
}

#[test]
fn acceptance11_no_quote_survives_the_term_rules() {
    for t in terms("a \"quoted\" thing and a [[link]] and back`ticks` \"x\"y") {
        assert!(!t.contains(['"', '`']), "{t}");
    }
}

#[test]
fn rule19_no_hits_no_block() {
    assert_eq!(block(&[], "/t/me"), None);
}

#[test]
fn rule20_acceptance6_keeps_only_docs_with_a_path() {
    let turn = Candidate { kind: Kind::Prompt, title: "T", path: "/t/a/doc.md" };
    let reply = Candidate { kind: Kind::Reply, title: "R", path: "/t/b/doc.md" };
    assert_eq!(block(&[turn, reply, doc("D", "")], ""), None);
    let got = block(&[turn, doc("D", "/t/c/doc.md")], "").unwrap();
    assert!(got.ends_with("- D\n  /t/c/doc.md") && !got.contains("/t/a/"));
}

#[test]
fn rule21_acceptance5_skips_the_current_task_by_prefix() {
    let hits = [doc("Me", "/t/me/doc.md"), doc("Other", "/t/other/doc.md")];
    let got = block(&hits, "/t/me").unwrap();
    assert!(got.contains("Other") && !got.contains("Me"));
    // A string prefix, not a folder test: "/t/me2" starts with "/t/me".
    assert_eq!(block(&[doc("Me2", "/t/me2/doc.md")], "/t/me"), None);
    // An empty task path skips nothing.
    assert!(block(&hits, "").unwrap().contains("Me"));
}

#[test]
fn rule20_acceptance7_stops_at_three_lines() {
    let hits = [doc("A", "/a"), doc("B", "/b"), doc("C", "/c"), doc("D", "/d"), doc("E", "/e")];
    let got = block(&hits, "").unwrap();
    assert_eq!(got.matches("\n- ").count(), 3);
    assert!(!got.contains("- D"));
}

#[test]
fn rule22_line_shape() {
    assert!(block(&[doc("Title", "/p/q")], "").unwrap().ends_with("\n\n- Title\n  /p/q"));
}

#[test]
fn rule23_acceptance8_block_matches_go_byte_for_byte() {
    let hits = [doc("Title one", "/t/one/doc.md"), doc("Title two", "/t/two/doc.md")];
    // The fixture is built from the Go literals by script.
    assert_eq!(block(&hits, "/t/me").as_deref(), Some(include_str!("golden_block.txt")));
    assert!(!include_str!("golden_block.txt").ends_with('\n'));
}

#[test]
fn acceptance4_rare_terms_reach_the_query_and_the_doc_the_block() {
    let t = terms("fix the one-shot reminder flag");
    assert_eq!(t, s(&["one-shot", "reminder", "flag"]));
    let c = counted(&[("one-shot", 2), ("reminder", 5), ("flag", 3)]);
    let rare = distinctive(&c, 100).unwrap();
    assert_eq!(query(&rare), "\"one-shot\" AND \"flag\" AND \"reminder\"");
    assert!(block(&[doc("Reminder work", "/t/r/doc.md")], "/t/me").is_some());
}

#[test]
fn constants_match_the_spec() {
    assert_eq!((BUDGET_MS, MAX_POINTERS, MIN_TERMS, MAX_TERMS), (250, 3, 2, 8));
    assert_eq!((AND_TERMS, MIN_AND_TERMS, SEARCH_LIMIT, TERM_FRACTION_DIVISOR), (3, 2, 5, 10));
}
