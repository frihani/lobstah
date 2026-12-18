use super::*;
use crate::output::sink::Sink;
use std::cell::RefCell;

fn words(args: &[&str]) -> Vec<String> {
    args.iter().map(|s| (*s).to_owned()).collect()
}

fn search_plan(query: &str, limit: usize, reindex: Reindex, format: Format) -> Plan {
    Plan::Search { query: query.to_owned(), limit, reindex, format }
}

fn fail(args: &[&str]) -> String {
    plan(&words(args)).unwrap_err().to_string()
}

#[test]
fn words_join_with_single_spaces_and_the_limit_defaults_to_10() {
    assert_eq!(
        plan(&words(&["AB-1234", "retry"])).unwrap(),
        search_plan("AB-1234 retry", 10, Reindex::No, Format::Text)
    );
}

#[test]
fn limit_takes_three_forms_and_flags_may_follow_words() {
    let want = search_plan("a b", 5, Reindex::No, Format::Text);
    assert_eq!(plan(&words(&["--limit", "5", "a", "b"])).unwrap(), want);
    assert_eq!(plan(&words(&["-n", "5", "a", "b"])).unwrap(), want);
    assert_eq!(plan(&words(&["a", "--limit=5", "b"])).unwrap(), want);
}

#[test]
fn limit_must_be_a_positive_number() {
    assert_eq!(fail(&["--limit", "0", "a"]), "find: --limit \"0\" is not a positive number");
    assert_eq!(fail(&["-n", "-3", "a"]), "find: --limit \"-3\" is not a positive number");
    assert_eq!(fail(&["--limit=x", "a"]), "find: --limit \"x\" is not a positive number");
    assert_eq!(fail(&["--limit=", "a"]), "find: --limit \"\" is not a positive number");
    assert_eq!(
        fail(&["--limit=99999999999999999999999", "a"]),
        "find: --limit \"99999999999999999999999\" is not a positive number"
    );
    assert_eq!(fail(&["--limit", "+5", "a"]), "find: --limit \"+5\" is not a positive number");
    assert_eq!(fail(&["--limit=+5", "a"]), "find: --limit \"+5\" is not a positive number");
    assert_eq!(fail(&["a", "--limit"]), "find: --limit needs a value");
    assert_eq!(fail(&["a", "-n"]), "find: --limit needs a value");
}

#[test]
fn a_large_limit_that_fits_is_accepted() {
    let big = i64::MAX.to_string();
    assert!(plan(&words(&["--limit", &big, "a"])).is_ok());
}

#[test]
fn help_wins_and_no_query_is_a_usage_error() {
    assert_eq!(plan(&words(&["a", "-h"])).unwrap(), Plan::Help);
    assert_eq!(plan(&words(&["--help"])).unwrap(), Plan::Help);
    assert!(plan(&words(&[])).unwrap_err().is::<Usage>());
    assert!(plan(&words(&["--limit", "3"])).unwrap_err().is::<Usage>());
    assert!(plan(&words(&["  "])).unwrap_err().is::<Usage>());
}

#[test]
fn an_unknown_double_dash_flag_fails_and_a_single_dash_word_is_a_word() {
    assert_eq!(fail(&["--nope", "a"]), "find: unknown flag --nope");
    assert_eq!(plan(&words(&["-x", "a"])).unwrap(), search_plan("-x a", 10, Reindex::No, Format::Text));
}

#[test]
fn reindex_and_json_are_flags() {
    assert_eq!(plan(&words(&["--reindex", "--json", "a"])).unwrap(), search_plan("a", 10, Reindex::Yes, Format::Json));
}

#[test]
fn markers_become_bold_yellow_with_highlight_and_vanish_without() {
    let text = "a \u{1}hit\u{2} b";
    assert_eq!(clean(text, Highlight::On), "a \u{1b}[1;33mhit\u{1b}[0m b");
    assert_eq!(clean(text, Highlight::Off), "a hit b");
}

#[test]
fn an_unclosed_marker_is_closed() {
    assert_eq!(clean("\u{1}hit", Highlight::On), "\u{1b}[1;33mhit\u{1b}[0m");
}

#[test]
fn control_characters_never_reach_the_output() {
    let text = "x\u{1b}[31m\r\u{7}\u{0}\u{85}\u{9b}\u{7f}y";
    for mode in [Highlight::On, Highlight::Off] {
        let out = clean(text, mode);
        assert!(!out.chars().any(char::is_control), "{out:?}");
        assert!(out.starts_with('x') && out.ends_with('y'));
    }
    assert_eq!(clean("é 日本", Highlight::Off), "é 日本");
}

#[test]
fn a_hit_prints_three_lines_and_a_missing_path_or_stamp_is_left_out() {
    let full = json!({"kind": "prompt", "title": "T", "snippet": "s", "path": "/p", "stamp": "2026-03-04T05:06:07Z"});
    assert_eq!(hit_lines(&full, Highlight::Off), ["prompt     2026-03-04  T", "           s", "           /p"]);
    let bare = json!({"kind": "doc", "title": "T"});
    assert_eq!(hit_lines(&bare, Highlight::Off), ["doc                    T"]);
}

#[test]
fn an_empty_result_names_the_query_and_the_row_count() {
    let (out, warn) = human(&json!({"index_rows": 42}), "zulu \u{1b}", Highlight::Off);
    assert_eq!(out, ["nothing matched \"zulu  \" in 42 indexed rows"]);
    assert!(warn.is_empty());
    assert_eq!(human(&json!({}), "q", Highlight::Off).0, ["nothing matched \"q\" in 0 indexed rows"]);
}

#[test]
fn a_sync_error_is_one_warning_and_the_hits_still_print() {
    let got = json!({"hits": [{"kind": "reply", "title": "T"}], "sync_error": "disk\u{1b}x"});
    let (out, warn) = human(&got, "q", Highlight::Off);
    assert_eq!(warn, ["the index may be stale: disk x"]);
    assert_eq!(out.len(), 1);
}

#[test]
fn an_empty_index_warns_on_stderr_and_prints_nothing() {
    let (out, warn) = human(&json!({"index_empty": true, "sync_error": "boom"}), "q", Highlight::Off);
    assert!(out.is_empty());
    assert_eq!(warn.len(), 2);
    assert_eq!(warn[1], "boom");
}

fn run_plan(p: &Plan, hl: Highlight, reply: &Value) -> (Vec<(String, Value)>, String, String) {
    let calls = RefCell::new(Vec::new());
    let (out, err) = (Sink::default(), Sink::default());
    let call = |m: &str, p: &Value| -> Result<Value, Failure> {
        calls.borrow_mut().push((m.to_owned(), p.clone()));
        Ok(if m == "search.reindex" { json!({"rows": 3, "turns": 2, "documents": 1}) } else { reply.clone() })
    };
    search(&call, p, hl, &mut &out, &mut &err).unwrap();
    (calls.into_inner(), out.text(), err.text())
}

#[test]
fn highlight_is_requested_only_when_on_and_never_in_json() {
    let reply = json!({"hits": [{"kind": "doc", "title": "T", "snippet": "\u{1}a\u{2}"}]});
    let text = search_plan("q", 7, Reindex::No, Format::Text);
    let (calls, out, _) = run_plan(&text, Highlight::On, &reply);
    assert_eq!(calls[0], ("search.query".to_owned(), json!({"query": "q", "limit": 7, "highlight": true})));
    assert!(out.contains("\u{1b}[1;33ma\u{1b}[0m"));
    let (calls, out, _) = run_plan(&text, Highlight::Off, &reply);
    assert_eq!(calls[0].1["highlight"], json!(false));
    assert!(!out.contains('\u{1b}') && !out.contains('\u{1}'));
    let as_json = search_plan("q", 7, Reindex::No, Format::Json);
    let (calls, out, _) = run_plan(&as_json, Highlight::On, &reply);
    assert_eq!(calls[0].1["highlight"], json!(false));
    assert!(serde_json::from_str::<Value>(&out).is_ok());
}

#[test]
fn reindex_runs_first_and_reports_on_stderr_in_text_mode_only() {
    let reply = json!({"index_rows": 3});
    let (calls, out, err) = run_plan(&search_plan("q", 10, Reindex::Yes, Format::Text), Highlight::Off, &reply);
    assert_eq!(calls.iter().map(|c| c.0.as_str()).collect::<Vec<_>>(), ["search.reindex", "search.query"]);
    assert_eq!(err, "indexed 3 rows from 2 turns and 1 documents\n");
    assert!(out.starts_with("nothing matched"));
    let (_, _, err) = run_plan(&search_plan("q", 10, Reindex::Yes, Format::Json), Highlight::Off, &reply);
    assert!(err.is_empty());
}

#[test]
fn json_keeps_the_sync_error_field_and_prints_no_warning() {
    let reply = json!({"hits": [], "sync_error": "late"});
    let (_, out, err) = run_plan(&search_plan("q", 10, Reindex::No, Format::Json), Highlight::Off, &reply);
    assert_eq!(serde_json::from_str::<Value>(&out).unwrap()["sync_error"], "late");
    assert!(err.is_empty());
}

#[test]
fn a_daemon_error_is_returned() {
    let (out, err) = (Sink::default(), Sink::default());
    let call = |_: &str, _: &Value| -> Result<Value, Failure> { Err("search is not available".into()) };
    let p = search_plan("q", 10, Reindex::No, Format::Text);
    let e = search(&call, &p, Highlight::Off, &mut &out, &mut &err).unwrap_err();
    assert_eq!(e.to_string(), "search is not available");
}

#[test]
fn help_prints_usage_on_stdout() {
    let (calls, out, _) = run_plan(&Plan::Help, Highlight::Off, &json!({}));
    assert!(calls.is_empty() && out.starts_with("usage: lobstah find"));
}

#[test]
fn bidi_format_characters_become_spaces() {
    let text = "a\u{202A}b\u{202E}c\u{2066}d\u{2069}e";
    for mode in [Highlight::On, Highlight::Off] {
        assert_eq!(clean(text, mode), "a b c d e");
    }
}

#[test]
fn flag_and_limit_echoes_are_cleaned() {
    assert_eq!(fail(&["--x\u{1b}[31m\u{202E}y", "a"]), "find: unknown flag --x [31m y");
    assert_eq!(fail(&["--limit=\u{1b}x", "a"]), "find: --limit \" x\" is not a positive number");
}

#[test]
fn control_characters_in_every_hit_field_never_reach_the_lines() {
    let dirty = "\u{1b}[31m\u{7}\r\u{85}\u{202E}";
    let hit = json!({"kind": dirty, "title": dirty, "path": dirty, "stamp": dirty, "snippet": dirty});
    for mode in [Highlight::On, Highlight::Off] {
        for line in hit_lines(&hit, mode) {
            assert!(!line.chars().any(|c| c.is_control() || is_bidi(c)), "{line:?}");
        }
    }
}

#[test]
fn a_daemon_error_text_is_cleaned_and_the_variant_stays() {
    let dirty = "bad \u{1b}[31m\u{7}\r\u{85}\u{202E}end";
    let wire = rpc::WireError { code: rpc::ErrorCode::InvalidRequest, message: dirty.to_owned() };
    let e = safe_error(Box::new(rpc::CallError::Remote(wire)));
    let text = e.to_string();
    assert!(!text.chars().any(|c| c.is_control() || is_bidi(c)), "{text:?}");
    assert!(text.starts_with("bad ") && text.ends_with("end"));
    assert!(matches!(e.downcast_ref::<rpc::CallError>(), Some(rpc::CallError::Remote(_))));
    let plain: Failure = dirty.into();
    assert!(!safe_error(plain).to_string().chars().any(char::is_control));
}

#[test]
fn both_daemon_calls_return_cleaned_errors() {
    let (out, err) = (Sink::default(), Sink::default());
    let call = |_: &str, _: &Value| -> Result<Value, Failure> { Err("boom\u{1b}[0m".into()) };
    for reindex in [Reindex::Yes, Reindex::No] {
        let p = search_plan("q", 10, reindex, Format::Text);
        let e = search(&call, &p, Highlight::Off, &mut &out, &mut &err).unwrap_err();
        assert_eq!(e.to_string(), "boom [0m");
    }
}
