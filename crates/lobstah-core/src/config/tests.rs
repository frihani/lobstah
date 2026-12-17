use super::*;
use alloc::borrow::ToOwned;
use alloc::format;

fn root(text: &str) -> Option<String> {
    parse(text).ok().and_then(|c| c.tasks_root)
}

fn err(text: &str) -> (&'static str, usize) {
    match parse(text) {
        Err(e) => (e.key, e.line),
        Ok(c) => panic!("accepted: {c:?}"),
    }
}

const REAL: &str = "\
# managed by hand
version: 1
notes_block:
  identity: true   # on
  notes: |
    tasks: not a key
    \tcode with a tab
  list:
    - one
    - two: 2
telegram:
  token_file: '~/x # y: z'
  chats:
  - 1
  - 2
workspace:
  root: ~/work/notesbox
  tasks: \"~/work/notesbox/tasks # not a comment: ok\"   # real comment
  task_directory: '{mm}-{dd}_{hh}_{slug}'
  extra:
    deep: 1
tasks:
  create_folder: on_demand
  archive_folder: true
  archive_dir: '{tasks}/archive/{yyyy}'
  rename_folder: false
  lead_model: opus
other: &anchor
  a: 1
copy: *anchor
";

#[test]
fn a_realistic_file_gives_the_known_keys() {
    let c = parse(REAL).unwrap_or_default();
    assert_eq!(c.tasks_root.as_deref(), Some("~/work/notesbox/tasks # not a comment: ok"));
    assert_eq!(c.task_directory.as_deref(), Some("{mm}-{dd}_{hh}_{slug}"));
    assert_eq!(c.create_folder, Some(CreateFolder::OnDemand));
    assert_eq!(c.archive_folder, Some(true));
    assert_eq!(c.archive_dir.as_deref(), Some("{tasks}/archive/{yyyy}"));
    assert_eq!(c.rename_folder, Some(false));
    assert_eq!(c.lead_model.as_deref(), Some("opus"));
}

#[test]
fn an_empty_text_gives_the_empty_config() {
    assert_eq!(parse(""), Ok(Config::default()));
    assert_eq!(parse("# only a comment\n\n"), Ok(Config::default()));
}

#[test]
fn a_known_key_under_an_unknown_section_is_ignored() {
    assert_eq!(parse("extras:\n  tasks: x\n  workspace: y\n"), Ok(Config::default()));
}

#[test]
fn a_crlf_text_and_a_bom_parse() {
    assert_eq!(root("workspace:\r\n  tasks: /a/b\r\n"), Some("/a/b".to_owned()));
    assert_eq!(root("\u{feff}workspace:\n  tasks: /a/b\n"), Some("/a/b".to_owned()));
}

#[test]
fn a_tab_in_an_indent_is_refused_with_the_line() {
    assert_eq!(err("workspace:\n\ttasks: /a\n"), ("file", 2));
}

#[test]
fn a_duplicate_known_key_is_refused() {
    assert_eq!(err("workspace:\n  tasks: /a\n  tasks: /b\n"), ("workspace.tasks", 3));
    assert_eq!(err("workspace:\n  tasks: /a\nworkspace:\n  task_directory: x{slug}\n"), ("workspace", 3));
}

#[test]
fn a_key_at_the_wrong_indent_is_refused() {
    assert_eq!(err("workspace:\n    tasks: /a\n  task_directory: '{slug}'\n"), ("workspace", 3));
}

#[test]
fn an_unterminated_quote_is_refused_with_the_key() {
    assert_eq!(err("workspace:\n  tasks: \"/a\n"), ("workspace.tasks", 2));
    assert_eq!(err("workspace:\n  tasks: '/a\n"), ("workspace.tasks", 2));
}

#[test]
fn text_after_a_quote_is_refused() {
    assert_eq!(err("workspace:\n  tasks: '/a' b\n"), ("workspace.tasks", 2));
}

#[test]
fn an_anchor_or_block_scalar_under_an_unknown_key_is_skipped() {
    let text = "x: &a\n  k: 1\ny: |\n  workspace:\n  \ttab\nworkspace:\n  tasks: /a\n";
    assert_eq!(root(text), Some("/a".to_owned()));
}

#[test]
fn a_block_scalar_in_a_known_section_is_skipped_on_an_unknown_key() {
    assert_eq!(root("workspace:\n  note: |\n    tasks: /no\n    \tmore\n  tasks: /yes\n"), Some("/yes".to_owned()));
}

#[test]
fn a_known_key_with_an_alias_or_block_value_is_refused() {
    assert_eq!(err("workspace:\n  tasks: *a\n"), ("workspace.tasks", 2));
    assert_eq!(err("workspace:\n  tasks: |\n    /a\n"), ("workspace.tasks", 2));
}

#[test]
fn a_wrong_value_names_the_key_and_line() {
    assert_eq!(err("tasks:\n  create_folder: sometimes\n"), ("tasks.create_folder", 2));
    assert_eq!(err("tasks:\n  archive_folder: maybe\n"), ("tasks.archive_folder", 2));
    assert_eq!(err("workspace:\n  task_directory: '{nope}'\n"), ("workspace.task_directory", 2));
}

#[test]
fn an_error_never_holds_a_value_from_the_text() {
    let e = parse("workspace:\n  task_directory: 'SECRET-{nope}-{slug}'\n").map(|_| ()).unwrap_err();
    assert!(!format!("{e}").contains("SECRET"));
    assert_eq!(format!("{e}"), "workspace.task_directory at line 2: the template has an unknown token");
}

#[test]
fn a_file_of_one_mebibyte_is_refused() {
    let big = "# x\n".repeat(1024 * 1024 / 4);
    assert_eq!(big.len(), 1024 * 1024);
    assert_eq!(err(&big), ("file", 0));
}

#[test]
fn a_root_line_that_is_not_a_key_is_refused() {
    assert_eq!(err("workspace:\n  tasks: /a\njust text\n"), ("file", 3));
}

#[test]
fn escapes_in_double_quotes_work_and_others_are_refused() {
    assert_eq!(root("workspace:\n  tasks: \"/a\\\\b\\\"c\"\n"), Some("/a\\b\"c".to_owned()));
    assert_eq!(err("workspace:\n  tasks: \"\\x\"\n"), ("workspace.tasks", 2));
    assert_eq!(root("workspace:\n  tasks: 'it''s'\n"), Some("it's".to_owned()));
}

fn flag(value: &str) -> Result<Option<bool>, (&'static str, usize)> {
    parse(&format!("tasks:\n  rename_folder: {value}\n")).map(|c| c.rename_folder).map_err(|e| (e.key, e.line))
}

#[test]
fn every_yaml_true_spelling_is_true() {
    for v in ["true", "True", "TRUE", "y", "Y", "yes", "Yes", "YES", "on", "On", "ON"] {
        assert_eq!(flag(v), Ok(Some(true)), "{v}");
    }
}

#[test]
fn every_yaml_false_spelling_is_false() {
    for v in ["false", "False", "FALSE", "n", "N", "no", "No", "NO", "off", "Off", "OFF"] {
        assert_eq!(flag(v), Ok(Some(false)), "{v}");
    }
}

#[test]
fn a_wrong_or_quoted_boolean_is_refused() {
    for v in ["tRue", "maybe", "1", "0", "oN", "\"true\"", "'false'", "'yes'"] {
        assert_eq!(flag(v), Err(("tasks.rename_folder", 2)), "{v}");
    }
    assert_eq!(flag("true # note"), Ok(Some(true)));
}

#[test]
fn a_missing_or_null_value_means_the_default() {
    for v in ["", "  ", "# only a comment", "~", "null", "Null", "NULL"] {
        assert_eq!(flag(v), Ok(None), "{v:?}");
    }
    let text = "workspace:\n  task_directory:\n  tasks: /a\ntasks:\n  create_folder: ~\n  archive_dir:\n  archive_folder: null\n";
    let c = parse(text).unwrap_or_default();
    assert_eq!((c.task_directory, c.create_folder, c.archive_dir, c.archive_folder), (None, None, None, None));
    assert_eq!(c.tasks_root.as_deref(), Some("/a"));
}

#[test]
fn an_empty_or_null_tasks_root_means_no_root() {
    for v in ["", "~", "null", "''", "\"\""] {
        let c = parse(&format!("workspace:\n  tasks: {v}\n")).unwrap_or_default();
        assert_eq!(c.tasks_root, None, "{v:?}");
    }
}

#[test]
fn a_quoted_tilde_is_text_and_a_tilde_path_is_text() {
    assert_eq!(root("workspace:\n  tasks: '~'\n"), Some("~".to_owned()));
    assert_eq!(root("workspace:\n  tasks: ~/x\n"), Some("~/x".to_owned()));
}

#[test]
fn a_null_key_still_counts_as_seen_for_duplicates() {
    assert_eq!(err("tasks:\n  archive_dir:\n  archive_dir: /x\n"), ("tasks.archive_dir", 3));
}

#[test]
fn a_template_without_slug_is_refused_with_the_key() {
    assert_eq!(err("workspace:\n  task_directory: '{yyyy}'\n"), ("workspace.task_directory", 2));
}

#[test]
fn a_template_with_a_control_character_is_refused() {
    assert_eq!(err("workspace:\n  task_directory: \"{slug}\\n\"\n"), ("workspace.task_directory", 2));
    assert_eq!(err("workspace:\n  task_directory: \"a\\t{slug}\"\n"), ("workspace.task_directory", 2));
}

#[test]
fn the_telegram_block_is_read() {
    let c = parse(
        "telegram:\n  enabled: true\n  token_file: ~/t.token\n  user_id: 42\n  chat_id: -1001\n  ack_text: \"ok\"\n  close_finished_topics_after: 240h\n  purge_finished_topics_after: 0\n  other: x\n",
    )
    .unwrap();
    let t = c.telegram;
    assert_eq!((t.enabled, t.user_id, t.chat_id), (true, 42, -1001));
    assert_eq!(t.token_file.as_deref(), Some("~/t.token"));
    assert_eq!(t.ack_text.as_deref(), Some("ok"));
    assert_eq!(t.close_finished_topics_after.as_deref(), Some("240h"));
    assert_eq!(t.purge_finished_topics_after.as_deref(), Some("0"));
}

#[test]
fn the_telegram_defaults_hold() {
    assert_eq!(parse("version: 1\n").unwrap().telegram, Telegram::default());
    let t = parse("telegram:\n  enabled:\n  user_id: ~\n  chat_id: 0\n").unwrap().telegram;
    assert_eq!((t.enabled, t.user_id, t.chat_id, t.token_file), (true, 0, 0, None));
}

#[test]
fn a_bad_telegram_value_names_the_key_and_the_line_only() {
    assert_eq!(err("telegram:\n  user_id: abc\n"), ("telegram.user_id", 2));
    assert_eq!(err("telegram:\n  chat_id: '5'\n"), ("telegram.chat_id", 2));
    assert_eq!(err("telegram:\n  enabled: maybe\n"), ("telegram.enabled", 2));
    assert_eq!(err("telegram:\n  enabled: true\n  enabled: false\n"), ("telegram.enabled", 3));
    assert_eq!(err("telegram:\n  enabled: true\ntelegram:\n"), ("telegram", 3));
    assert_eq!(err("telegram:\n    enabled: true\n  chat_id: 1\n"), ("telegram", 3));
}

#[test]
fn the_close_after_key_reads_durations_and_falls_back_to_the_default() {
    let after =
        |v: &str| parse(&format!("telegram:\n  close_finished_topics_after: {v}\n")).unwrap().telegram.close_after_s();
    assert_eq!(parse("telegram:\n  enabled: true\n").unwrap().telegram.close_after_s(), 864_000);
    assert_eq!((after("240h"), after("\"90m\""), after("30"), after("1h30m")), (864_000, 5_400, 30, 5_400));
    assert_eq!((after("0"), after("0s")), (0, 0));
    assert_eq!((after("soon"), after("-5h"), after("null"), after("1x")), (864_000, 864_000, 864_000, 864_000));
}

#[test]
fn the_three_telegram_switches_default_to_true() {
    for text in ["version: 1\n", "telegram:\n  user_id: 1\n", "telegram:\n  enabled:\n  poll:\n  permission_cards:\n"] {
        let t = parse(text).unwrap().telegram;
        assert_eq!((t.enabled, t.poll, t.permission_cards), (true, true, true), "{text}");
    }
}

#[test]
fn an_explicit_false_turns_each_telegram_switch_off() {
    let t = parse("telegram:\n  enabled: false\n").unwrap().telegram;
    assert_eq!((t.enabled, t.poll, t.permission_cards), (false, true, true));
    let t = parse("telegram:\n  poll: false\n").unwrap().telegram;
    assert_eq!((t.enabled, t.poll, t.permission_cards), (true, false, true));
    let t = parse("telegram:\n  permission_cards: false\n").unwrap().telegram;
    assert_eq!((t.enabled, t.poll, t.permission_cards), (true, true, false));
}

#[test]
fn the_permission_cards_key_reads_true_and_false() {
    assert!(parse("telegram:\n  enabled: true\n").unwrap().telegram.permission_cards);
    assert!(parse("telegram:\n  permission_cards: true\n").unwrap().telegram.permission_cards);
    assert!(!parse("telegram:\n  permission_cards: false\n").unwrap().telegram.permission_cards);
    assert_eq!(err("telegram:\n  permission_cards: maybe\n"), ("telegram.permission_cards", 2));
}

#[test]
fn the_poll_key_reads_true_and_false() {
    assert!(parse("telegram:\n  enabled: true\n").unwrap().telegram.poll);
    assert!(parse("telegram:\n  enabled: true\n  poll: true\n").unwrap().telegram.poll);
    assert!(!parse("telegram:\n  poll: false\n").unwrap().telegram.poll);
    assert!(parse("telegram:\n  poll:\n").unwrap().telegram.poll);
    assert_eq!(err("telegram:\n  poll: maybe\n"), ("telegram.poll", 2));
    assert_eq!(err("telegram:\n  poll: true\n  poll: false\n"), ("telegram.poll", 3));
}
