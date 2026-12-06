use super::tests::{cmds, none, v};
use super::*;
use alloc::format;

#[test]
fn a_backslash_join_inside_an_open_quote_drops_the_command() {
    none("! echo \"x\\\n   y\"");
    none("! echo 'a\\\nb'");
    none("! echo \"it's");
    assert_eq!(cmds("! echo \"it's ok\""), v(&["echo \"it's ok\""]));
}

#[test]
fn a_join_with_closed_quotes_or_none_goes_through() {
    assert_eq!(cmds("! git log \\\n  --oneline"), v(&["git log --oneline"]));
    assert_eq!(cmds("! ab\\\ncd"), v(&["abcd"]));
    assert_eq!(cmds("! echo \"a b\" \\\n  c"), v(&["echo \"a b\" c"]));
    assert_eq!(cmds("! echo \\\"x \\\ny"), v(&["echo \\\"x y"]));
    assert_eq!(cmds("! echo 'a\\' \\\nb"), v(&["echo 'a\\' b"]));
}

#[test]
fn a_continuation_in_a_shell_fence_follows_the_outside_rule() {
    none("```sh\n! a \\\n- b\n```");
    none("```sh\n! a \\\n> b\n```");
}

#[test]
fn the_review_trace_offers_nothing() {
    // CommonMark: "```markdown" opens a fence. The line with 4 spaces is indented 4 or more, so it cannot close
    // it. It is content, so "! a" is content. The next "```" closes the fence. "```python" opens a second
    // fence, so "! b" is content, and the last "```" closes it. Nothing is outside a fence, so the result is [].
    none("```markdown\n    ```\n! a\n```\n```python\n! b\n```");
}

#[test]
fn an_indented_or_listed_fence_is_of_unknown_kind() {
    none("    ```python\n    ! pip install x\n    ```");
    none("- ```python\n  ! x\n  ```");
    none("- ```bash\n  ! x\n  ```");
    none("    ```bash\n! x\n    ```");
    none("\t```sh\n! x\n\t```");
    assert_eq!(cmds("- ```bash\n  ! x\n  ```\n! y"), v(&["y"]));
}

#[test]
fn a_shell_fence_counts_only_its_column_zero_bang_lines() {
    assert_eq!(cmds("```bash\n! make\n```"), v(&["make"]));
    assert_eq!(cmds("~~~sh\n! make\n~~~"), v(&["make"]));
    assert_eq!(cmds("   ```sh\n! make\n   ```"), v(&["make"]));
    assert_eq!(cmds("````sh\n```\n! x\n````"), v(&["x"]));
    none("````\n```\n! x\n````");
    assert_eq!(cmds("```bash\n! a\n~~~\n! b\n```"), v(&["a", "b"]));
}

#[test]
fn an_unclosed_fence_runs_to_the_end() {
    none("```python\n! x");
    assert_eq!(cmds("```bash\n! x"), v(&["x"]));
}

#[test]
fn a_closer_may_end_in_a_tab_and_a_later_line_counts() {
    assert_eq!(cmds("```python\n! no\n```\t\n! after"), v(&["after"]));
    assert_eq!(cmds("```python\n! no\n```  \n! after"), v(&["after"]));
    assert_eq!(cmds("```bash\n! a\n```\n! after"), v(&["a", "after"]));
    none("```python\n! no\n``` x\n! still");
    none("```python\n! no\n``\n! still");
}

#[test]
fn a_fence_line_while_waiting_for_a_join_drops_the_command_and_keeps_its_meaning() {
    assert_eq!(cmds("! a \\\n```python\n! b\n```\n! c"), v(&["c"]));
    assert_eq!(cmds("```bash\n! a \\\n```\n! b"), v(&["b"]));
}

#[test]
fn the_new_invisible_characters_are_refused() {
    for c in [
        '\u{180f}',
        '\u{2800}',
        '\u{fffc}',
        '\u{13430}',
        '\u{1343f}',
        '\u{1bca0}',
        '\u{1bca3}',
        '\u{1d173}',
        '\u{1d17a}',
    ] {
        none(&format!("! ls {c}-la"));
    }
}

#[test]
fn a_reply_of_fences_quotes_and_backslashes_is_read_in_linear_time() {
    let unit = "```bash\n! echo \"a\\\n```\n! echo 'b \\\n~~~\n```python\n! c\n```\n";
    let reply = unit.repeat(REPLY_MAX_BYTES / unit.len() + 1);
    let reply = bounded_reply(&reply);
    assert!(reply.len() > REPLY_MAX_BYTES - 100);
    assert!(cmds(reply).len() <= reply.len());
    let nested = "- ```a\n  ! x \\\n".repeat(REPLY_MAX_BYTES / 15);
    none(&nested);
    let open_quote = format!("! {}", "'a \\\n".repeat(REPLY_MAX_BYTES / 5));
    none(&open_quote);
}

#[test]
fn a_bare_closing_line_after_a_wrong_nesting_opens_no_shell_fence() {
    // The first bare line closes the markdown fence. The second opens a fence with no info string.
    none("```markdown\n```sh\n! x\n```\n```\n! b\n```");
}

#[test]
fn a_typed_command_follows_the_offer_rules_and_the_quote_scan() {
    for good in ["echo hi", "echo \"a b\" 'c'", "echo it\\'s", "ls | wc -l > $HOME/o; echo `x`"] {
        assert!(typed_command_ok(good), "{good}");
    }
    for bad in ["", "a\tb", "a\nb", "a\u{1}b", "a\u{a0}b", "a\u{200b}b", "echo 'x", "echo \"x", "ab\\"] {
        assert!(!typed_command_ok(bad), "{bad:?}");
    }
    assert!(typed_command_ok(&"a".repeat(MAX_COMMAND_BYTES)));
    assert!(!typed_command_ok(&"a".repeat(MAX_COMMAND_BYTES + 1)));
}
