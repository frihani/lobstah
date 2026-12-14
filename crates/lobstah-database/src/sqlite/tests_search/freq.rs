//! Document frequency of a term (Go `TermDocFreq`): every row kind counts, the term is one quoted phrase.

use super::*;

fn filled(name: &str) -> Rig {
    let r = rig(name, Some("/r"));
    r.store.insert(&task(1, "Alpha")).unwrap();
    r.turn(1, "zebra quartz", Some("zebra reply"));
    r.files.lock().unwrap().push((meta("f", "a.md", 5), "zebra mangrove one-shot flag".to_owned()));
    r.search.reindex().unwrap();
    r
}

#[test]
fn a_present_term_counts_rows_of_every_kind() {
    let r = filled("freq-present");
    assert_eq!(r.search.term_rows("zebra").unwrap(), 3, "prompt, reply and doc");
    assert_eq!(r.search.term_rows("quartz").unwrap(), 1, "prompt only");
    assert_eq!(r.search.term_rows("mangrove").unwrap(), 1, "doc only");
    assert_eq!(r.search.index_rows().unwrap(), 3);
}

#[test]
fn an_absent_term_counts_zero() {
    let r = filled("freq-absent");
    assert_eq!(r.search.term_rows("nothing").unwrap(), 0);
}

#[test]
fn a_hyphenated_term_is_a_phrase_and_never_a_syntax_error() {
    let r = filled("freq-hyphen");
    assert_eq!(r.search.term_rows("one-shot").unwrap(), 1);
    assert_eq!(r.search.term_rows("flag-missing").unwrap(), 0);
    for odd in ["a\"b", "AND", "(", "NEAR(a", "x*", "-", "\"", ""] {
        assert!(r.search.term_rows(odd).is_ok(), "{odd:?}");
    }
}

#[test]
fn an_empty_index_has_no_rows_and_every_term_counts_zero() {
    let r = rig("freq-empty", None);
    assert_eq!(r.search.index_rows().unwrap(), 0);
    assert_eq!(r.search.term_rows("zebra").unwrap(), 0);
}
