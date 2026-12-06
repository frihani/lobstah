use super::*;
use alloc::borrow::ToOwned;
use alloc::format;
use alloc::string::ToString;
use alloc::vec;

pub(super) fn cmds(reply: &str) -> Vec<String> {
    bang_commands(reply)
}

pub(super) fn v(items: &[&str]) -> Vec<String> {
    items.iter().map(ToString::to_string).collect()
}

pub(super) fn none(text: &str) {
    assert_eq!(cmds(text), Vec::<String>::new(), "{text:?}");
}

#[test]
fn a_plain_line_is_a_command() {
    assert_eq!(cmds("text\n! make test\nmore"), v(&["make test"]));
    assert_eq!(cmds("   !   spaced   "), v(&["spaced"]));
    assert_eq!(cmds("! make test\r\n! two\r"), v(&["make test", "two"]));
    none("!\tmake test");
}

#[test]
fn a_trailing_backslash_joins_lines_as_bash_does() {
    assert_eq!(cmds("! a \\\n  b \\\n c\n! d"), v(&["a b c", "d"]));
    assert_eq!(cmds("! git log \\\n  --oneline"), v(&["git log --oneline"]));
    assert_eq!(cmds("! git log\\\n  --oneline"), v(&["git log --oneline"]));
    assert_eq!(cmds("! ab\\\ncd"), v(&["abcd"]));
    assert_eq!(cmds("- ! ab \\\n  cd\n! next"), v(&["ab cd", "next"]));
    assert_eq!(cmds("! echo a\\\\\n! b"), v(&["echo a\\\\", "b"]));
}

#[test]
fn a_missing_or_bad_continuation_drops_the_command() {
    none("! last \\");
    none("! last \\\n");
    assert_eq!(cmds("! a \\\n\n! b"), v(&["b"]));
    none("! a \\\n  ");
    assert_eq!(cmds("! a \\\n! b"), v(&["b"]));
    assert_eq!(cmds("! a \\\n- ! b"), v(&["b"]));
    none("! a \\\n```\n! b\n```");
    assert_eq!(cmds("! a \\\n```sh\n! b\n```"), v(&["b"]));
    none("```\n! a \\\n```");
    none("! a \\ \nb");
}

#[test]
fn a_quote_after_a_backslash_is_not_a_redirect() {
    none("> ! git log \\\n> --oneline");
    none("! git log \\\n> --oneline");
    none("! git log \\\n- --oneline");
    assert_eq!(cmds("! rm \\\n-rf x"), v(&["rm -rf x"]));
}

#[test]
fn a_backtick_span_must_be_the_whole_line() {
    assert_eq!(cmds("`! make test`"), v(&["make test"]));
    assert_eq!(cmds("``! a ` b``"), v(&["a ` b"]));
    assert_eq!(cmds("`` ! a ``` x ``"), v(&["a ``` x"]));
    none("`` ! a `` x ``");
    assert_eq!(cmds("! echo `date`"), v(&["echo `date`"]));
    assert_eq!(cmds("1. `! one`"), v(&["one"]));
    for text in ["`! a` or `! b`", "`! a``", "``! a`", "`! a` b", "`! a \\`\nb", "``"] {
        none(text);
    }
}

#[test]
fn list_items_count_and_block_quotes_do_not() {
    assert_eq!(cmds("- ! two"), v(&["two"]));
    assert_eq!(cmds("  * ! four\n+ ! five\n12) ! six\n- 1. ! seven"), v(&["four", "five", "six", "seven"]));
    for text in ["> ! three", "> - ! x", ">> 1. `! eight`", "- > ! x", "> ! Note: this is important"] {
        none(text);
    }
}

#[test]
fn a_fence_line_needs_a_shell_fence_and_column_zero() {
    assert_eq!(cmds("```sh\n! ls -la\n! pwd\n```\n"), v(&["ls -la", "pwd"]));
    assert_eq!(cmds("```bash\n! grep -q x f\n```"), v(&["grep -q x f"]));
    assert_eq!(cmds("~~~sh\n! a \\\n  --b\n~~~\n! c"), v(&["a --b", "c"]));
    none("~~~\n! a \\\n  --b\n~~~");
    assert_eq!(cmds("~~~\n! a\n~~~\n! c"), v(&["c"]));
    none("```text\n! x\n```");
    none("```\n! x\n```");
    for lang in SHELL_FENCES {
        assert_eq!(cmds(&format!("```{lang}\n! x\n```")), v(&["x"]), "{lang}");
    }
    assert_eq!(cmds("```Bash title=a\n! x\n```"), v(&["x"]));
    for lang in ["diff", "patch", "python", "rust", "json", "unknown", "yaml"] {
        none(&format!("```{lang}\n! x\n```"));
    }
    none("```\n- ! x\n+ ! x\n  ! x\n> ! x\n```");
    assert_eq!(cmds("```diff\n! x\n```\n! y"), v(&["y"]));
    none("```");
}

#[test]
fn lines_that_only_look_alike_do_not_count() {
    for text in ["!", "!!", "!= 3", "!important", "![alt](url)", "Run it! now", "x ! y", "!ls", "a\n- !x", "1.! x"] {
        none(text);
    }
}

#[test]
fn empty_text_and_special_characters_are_refused() {
    none("! \n!  \n! \\\n");
    assert_eq!(cmds("! `"), v(&["`"]));
    for bad in ["a\0b", "a\u{7}b", "a\u{7f}b", "a\u{85}b", "a\tb", "a\rb"] {
        none(&format!("! {bad}"));
    }
    for c in ['\u{ad}', '\u{200b}', '\u{200f}', '\u{202a}', '\u{202e}', '\u{2060}', '\u{2069}', '\u{feff}'] {
        none(&format!("! ls {c}-la"));
        none(&format!("! ls -la{c}"));
    }
    for c in ['\u{a0}', '\u{202f}', '\u{2003}', '\u{3000}', '\u{2028}'] {
        none(&format!("! make{c}test"));
    }
    none("!\u{a0}ls");
    none("\u{a0}! ls");
    assert_eq!(cmds("! ok\n! a\tb\n! fine"), v(&["ok", "fine"]));
}

#[test]
fn the_length_cap_is_1000_bytes() {
    let at_cap = "a".repeat(MAX_COMMAND_BYTES);
    let over = "a".repeat(MAX_COMMAND_BYTES + 1);
    assert_eq!(cmds(&format!("! {at_cap}\n! {over}\n! ok")), vec![at_cap, "ok".to_owned()]);
    none(&format!("! {}", "é".repeat(501)));
}

#[test]
fn non_ascii_text_is_kept() {
    assert_eq!(cmds("! echo 'héllo wörld ✓'\n! grep 日本語 f"), v(&["echo 'héllo wörld ✓'", "grep 日本語 f"]));
}

#[test]
fn repeats_stay_in_order() {
    assert_eq!(cmds("! a\n! b\n! a"), v(&["a", "b", "a"]));
}

#[test]
fn a_reply_at_the_size_cap_is_read_in_linear_time() {
    let empty = "! ".repeat(REPLY_MAX_BYTES / 2);
    assert_eq!(empty.len(), REPLY_MAX_BYTES);
    none(&empty);
    let lines = "! a\n".repeat(REPLY_MAX_BYTES / 4);
    assert_eq!(cmds(&lines).len(), REPLY_MAX_BYTES / 4);
    let joins = "! a \\\n".repeat(REPLY_MAX_BYTES / 6);
    assert!(cmds(&joins).len() <= 1);
    none(&">".repeat(REPLY_MAX_BYTES));
    none(&format!("!{}", " \\".repeat(REPLY_MAX_BYTES / 2)));
    let ticks = format!("`! {}`", "`a".repeat(REPLY_MAX_BYTES / 2 - 2));
    assert!(cmds(&ticks).len() <= 1);
}
