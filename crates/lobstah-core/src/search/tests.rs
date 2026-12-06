use super::*;

fn raw(kind: Kind, lineage: &str, raw: f64) -> RawHit {
    RawHit {
        kind,
        lineage: lineage.to_owned(),
        title: String::new(),
        path: String::new(),
        stamp: String::new(),
        raw,
        snippet: String::new(),
    }
}

#[test]
fn rewrite_follows_the_spec_table() {
    let cases = [
        ("AB-1234", "\"AB-1234\""),
        ("migration", "migration"),
        ("snake_case", "snake_case"),
        ("AB-12*", "\"AB-12\"*"),
        ("mig*", "mig*"),
        ("\"a b-c\" x-y", "\"a b-c\" \"x-y\""),
        ("(a-b OR c) AND NOT d", "(\"a-b\" OR c) AND NOT d"),
        ("a,b-c", "a,\"b-c\""),
        ("a\tb-c\nd", "a\t\"b-c\"\nd"),
        ("\"open phrase", "\"open phrase"),
        ("x \"open y-z", "x \"open y-z"),
        ("a.b", "\"a.b\""),
        ("*", "*"),
        ("caf\u{e9}", "caf\u{e9}"),
        ("", ""),
    ];
    for (input, want) in cases {
        assert_eq!(rewrite_query(input), want, "input {input:?}");
    }
}

#[test]
fn turn_rows_split_and_skip_blank_parts() {
    let rows = turn_rows("t1", "Title", "ask", "  \n", "s", "e");
    assert_eq!(rows.len(), 1);
    assert_eq!((rows[0].kind, rows[0].stamp.as_str()), (Kind::Prompt, "e"));
    let rows = turn_rows("t1", "", "ask", "answer", "s", "");
    assert_eq!(rows.iter().map(|r| r.kind).collect::<Vec<_>>(), [Kind::Prompt, Kind::Reply]);
    assert_eq!(rows[1].stamp, "s");
    assert!(turn_rows("t1", "T", " ", "", "s", "").is_empty());
}

#[test]
fn markers_leave_title_and_body() {
    let rows = turn_rows("t", "a\u{1}b", "x\u{2}y", "", "s", "");
    assert_eq!((rows[0].title.as_str(), rows[0].body.as_str()), ("ab", "xy"));
    assert!(turn_rows("t", "", "\u{1}\u{2}", "", "s", "").is_empty());
}

#[test]
fn doc_rows_follow_the_rules() {
    let row = doc_row("/r/f", "f", "/r/f/a.md", "text", 1_700_000_000_000_000_000).unwrap();
    assert_eq!((row.kind, row.title.as_str(), row.stamp.as_str()), (Kind::Doc, "f", "2023-11-14T22:13:20Z"));
    assert!(doc_row("/r/f", "f", "/r/f/a.md", "  \n", 0).is_none());
    assert!(is_doc_folder("work") && !is_doc_folder(".git") && !is_doc_folder(""));
    assert!(is_doc_file("a.md") && !is_doc_file("a.txt") && !is_doc_file("a.md.bak"));
}

#[test]
fn clean_path_is_lexical() {
    assert_eq!(clean_path("/a//b/./c/"), "/a/b/c");
    assert_eq!(clean_path("a/b/"), "a/b");
}

#[test]
fn rank_flips_weights_folds_and_keeps_ties_in_order() {
    let hits = alloc::vec![
        raw(Kind::Reply, "a", -4.0),
        raw(Kind::Prompt, "a", -3.0),
        raw(Kind::Doc, "b", -3.0),
        raw(Kind::Prompt, "c", -2.0),
        raw(Kind::Prompt, "d", -2.0),
    ];
    let out = rank(hits.clone(), 10);
    let order: Vec<&str> = out.iter().map(|h| h.lineage.as_str()).collect();
    assert_eq!(order, ["a", "b", "c", "d"]);
    assert_eq!(out[0].kind, Kind::Prompt);
    assert!((out[0].score - 3.0).abs() < 1e-9 && (out[1].score - 2.4).abs() < 1e-9);
    assert_eq!(rank(hits, 2).len(), 2);
}

#[test]
fn a_prompt_outranks_a_reply_of_equal_relevance() {
    let out = rank(alloc::vec![raw(Kind::Reply, "r", -1.0), raw(Kind::Prompt, "p", -1.0)], 5);
    assert_eq!(out[0].lineage, "p");
}

#[test]
fn snippets_fold_and_follow_the_marker_rule() {
    assert_eq!(pick_snippet("a \u{1}b\u{2}\n  c", "", true), "a \u{1}b\u{2} c");
    assert_eq!(pick_snippet("a \u{1}b\u{2}\n  c", "", false), "a b c");
    assert_eq!(pick_snippet("body", "the \u{1}t\u{2}", true), "the \u{1}t\u{2}");
    assert_eq!(pick_snippet("body", "the \u{1}t\u{2}", false), "the t");
    assert_eq!(pick_snippet("body", "plain", true), "body");
}

#[test]
fn limits_and_scan_sizes() {
    assert_eq!(effective_limit(None, 20), 20);
    assert_eq!(effective_limit(Some(0), 20), 20);
    assert_eq!(effective_limit(Some(-3), 20), 20);
    assert_eq!(effective_limit(Some(5), 20), 5);
    assert_eq!((scan_rows(5), scan_rows(20)), (200, 500));
}

#[test]
fn the_invalid_message_has_the_spec_form() {
    let m = invalid_message("\"x", engine_detail("fts5: syntax error near \"\""));
    assert_eq!(
        m,
        "\"\\\"x\" is not a valid search: syntax error near \"\" (AND, OR, NOT and \"quoted phrases\" are supported)"
    );
}

#[test]
fn tasks_map_by_id_or_folder_and_keep_the_best() {
    let h = |kind, lineage: &str, raw| Hit {
        kind,
        lineage: lineage.to_owned(),
        title: String::new(),
        path: String::new(),
        stamp: String::new(),
        snippet: String::new(),
        score: raw,
    };
    let hits = [
        h(Kind::Prompt, "t1", 2.0),
        h(Kind::Doc, "/r/f", 3.0),
        h(Kind::Doc, "/r/none", 9.0),
        h(Kind::Prompt, "t2", 1.0),
    ];
    let tasks = [TaskKey { id: "t1", folder: Some("/r//f/") }, TaskKey { id: "t2", folder: None }];
    let out = map_tasks(&hits, &tasks, 10);
    assert_eq!(out.iter().map(|m| m.task_id.as_str()).collect::<Vec<_>>(), ["t1", "t2"]);
    assert_eq!(out[0].kind, Kind::Doc);
    assert_eq!(map_tasks(&hits, &tasks, 1).len(), 1);
}

#[test]
fn time_helpers_round_trip() {
    assert_eq!(epoch_secs("2023-11-14T22:13:20Z"), Some(1_700_000_000));
    assert_eq!(rfc3339(1_700_000_000), "2023-11-14T22:13:20Z");
    assert_eq!(epoch_secs("bad"), None);
}
