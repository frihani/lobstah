//! Line edits of the `telegram:` block of `config.yaml`. Every other line stays byte for byte.

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::Path;

/// The block is written in a style this editor does not touch, such as `telegram: {..}`.
#[derive(Debug, PartialEq, Eq)]
pub struct NotBlock;

fn is_blank_or_comment(line: &str) -> bool {
    let t = line.trim();
    t.is_empty() || t.starts_with('#')
}

/// The key of a line, with one pair of quotes removed as the daemon's reader does.
fn key_of(line: &str) -> Option<&str> {
    let (key, _) = line.trim_start().split_once(':')?;
    let key = key.trim();
    let bare = key.strip_prefix('"').and_then(|k| k.strip_suffix('"'));
    Some(bare.or_else(|| key.strip_prefix('\'').and_then(|k| k.strip_suffix('\''))).unwrap_or(key))
}

fn indent_of(line: &str) -> &str {
    &line[..line.len() - line.trim_start().len()]
}

/// Sets the keys, then reads the new text back with the daemon's parser. `poll` becomes true; a line that is already true stays as is.
///
/// # Errors
///
/// Fails when the block cannot be edited, or when the new text does not read back with these values.
pub fn edit_checked(text: &str, user: i64, chat: i64) -> Result<String, NotBlock> {
    let mut pairs = vec![("enabled", "true".to_owned()), ("user_id", user.to_string()), ("chat_id", chat.to_string())]; // no-mut: poll is appended
    if !lobstah_core::config::parse(text).is_ok_and(|c| c.telegram.poll) {
        pairs.push(("poll", "true".to_owned()));
    }
    let new = set_keys(text, &pairs)?;
    let same = lobstah_core::config::parse(&new).is_ok_and(|c| {
        c.telegram.enabled && c.telegram.poll && c.telegram.user_id == user && c.telegram.chat_id == chat
    });
    if same { Ok(new) } else { Err(NotBlock) }
}

/// The index after the last line of the block that starts at `head`.
fn block_end(lines: &[String], head: usize) -> usize {
    lines
        .iter()
        .enumerate()
        .skip(head + 1)
        .find(|(_, l)| !is_blank_or_comment(l) && !l.starts_with([' ', '\t']))
        .map_or(lines.len(), |(i, _)| i)
}

/// Sets each `key: value` in the top-level `telegram:` block. A missing block is appended.
///
/// # Errors
///
/// Fails when the `telegram:` key holds a value on its own line.
pub fn set_keys(text: &str, pairs: &[(&str, String)]) -> Result<String, NotBlock> {
    let mut lines: Vec<String> = text.split_inclusive('\n').map(str::to_owned).collect(); // no-mut: lines are replaced and inserted
    let Some(head) = lines.iter().position(|l| l.starts_with("telegram:")) else {
        let mut out = text.to_owned(); // no-mut: the block is appended
        if !out.is_empty() && !out.ends_with('\n') {
            out.push('\n');
        }
        out.push_str("telegram:\n");
        for (k, v) in pairs {
            out.extend(["  ", k, ": ", v, "\n"]);
        }
        return Ok(out);
    };
    let rest = lines[head]["telegram:".len()..].trim();
    if !rest.is_empty() && !rest.starts_with('#') {
        return Err(NotBlock);
    }
    let end = block_end(&lines, head);
    let first = lines[head + 1..end].iter().find(|l| !is_blank_or_comment(l));
    let indent: String = first.map_or("  ", |l| indent_of(l)).to_owned();
    let eol = if lines[head].ends_with("\r\n") { "\r\n" } else { "\n" };
    if !lines[head].ends_with('\n') {
        lines[head].push('\n');
    }
    for (key, value) in pairs.iter().rev() {
        let end_now = block_end(&lines, head);
        let direct = |l: &String| !is_blank_or_comment(l) && indent_of(l) == indent && key_of(l) == Some(*key);
        let found = lines[head + 1..end_now].iter().position(direct);
        let new = format!("{indent}{key}: {value}{eol}");
        match found {
            Some(off) => lines[head + 1 + off] = new,
            None => lines.insert(head + 1, new),
        }
    }
    Ok(lines.concat())
}

/// Replaces the file at `path` through a temp file. The existing mode stays. A new file gets 0600.
///
/// # Errors
///
/// Fails when the file cannot be read or written.
pub fn write_keep_mode(path: &Path, text: &str) -> io::Result<()> {
    let mode = fs::metadata(path).map_or(0o600, |m| m.permissions().mode() & 0o777);
    let dir = path.parent().unwrap_or(Path::new("."));
    let temp = dir.join(format!(".config.tmp{}", std::process::id()));
    let result = (|| {
        let mut file = OpenOptions::new().write(true).create(true).truncate(true).mode(mode).open(&temp)?; // no-mut: write_all needs &mut
        file.write_all(text.as_bytes())?;
        file.set_permissions(fs::Permissions::from_mode(mode))?;
        file.sync_all()?;
        fs::rename(&temp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(k: &'static str, v: &str) -> (&'static str, String) {
        (k, v.to_owned())
    }

    #[test]
    fn a_missing_block_is_appended_and_other_text_stays() {
        let out = set_keys("# top\ntasks: x", &[p("user_id", "7")]).unwrap();
        assert_eq!(out, "# top\ntasks: x\ntelegram:\n  user_id: 7\n");
        assert_eq!(set_keys("", &[p("enabled", "false")]).unwrap(), "telegram:\n  enabled: false\n");
    }

    #[test]
    fn keys_are_replaced_in_place_or_added_and_the_rest_is_untouched() {
        let src = "a: 1 # keep\ntelegram:\n  # note\n  enabled: false\n    \n  poll: true # p\nother:\n  user_id: 99\n";
        let out = set_keys(src, &[p("enabled", "true"), p("user_id", "7"), p("chat_id", "22")]).unwrap();
        let want = "a: 1 # keep\ntelegram:\n  user_id: 7\n  chat_id: 22\n  # note\n  enabled: true\n    \n  poll: true # p\nother:\n  user_id: 99\n";
        assert_eq!(out, want);
    }

    #[test]
    fn the_indent_of_the_block_is_kept() {
        let out = set_keys("telegram:\n    poll: true\n", &[p("chat_id", "2")]).unwrap();
        assert_eq!(out, "telegram:\n    chat_id: 2\n    poll: true\n");
    }

    #[test]
    fn a_nested_key_is_left_alone() {
        let src = "telegram:\n  extra:\n    user_id: 5\n  user_id: 0\n";
        let want = "telegram:\n  enabled: true\n  chat_id: 22\n  poll: true\n  extra:\n    user_id: 5\n  user_id: 7\n";
        assert_eq!(edit_checked(src, 7, 22), Ok(want.to_owned()));
    }

    #[test]
    fn a_quoted_key_is_the_same_key() {
        let src = "telegram:\n  \"user_id\": 5\n  enabled: false\n";
        let want = "telegram:\n  chat_id: 22\n  poll: true\n  user_id: 7\n  enabled: true\n";
        assert_eq!(edit_checked(src, 7, 22), Ok(want.to_owned()));
    }

    #[test]
    fn a_key_twice_at_child_level_is_refused_by_the_reader() {
        let src = "telegram:\n  user_id: 5\n  user_id: 6\n";
        assert!(lobstah_core::config::parse(src).is_err());
        assert_eq!(edit_checked(src, 7, 22), Err(NotBlock));
    }

    #[test]
    fn crlf_line_ends_are_kept() {
        let want = "telegram:\r\n  enabled: true\r\n  user_id: 7\r\n  chat_id: 22\r\n  poll: true\r\n";
        assert_eq!(edit_checked("telegram:\r\n  poll: true\r\n", 7, 22), Ok(want.to_owned()));
    }

    #[test]
    fn an_absent_poll_is_added_after_chat_id() {
        let want = "telegram:\n  enabled: true\n  user_id: 7\n  chat_id: 22\n  poll: true\n  token_file: t\n";
        assert_eq!(edit_checked("telegram:\n  token_file: t\n", 7, 22), Ok(want.to_owned()));
    }

    #[test]
    fn poll_false_becomes_true() {
        let want = "telegram:\n  enabled: true\n  user_id: 7\n  chat_id: 22\n  poll: true\n";
        assert_eq!(edit_checked("telegram:\n  poll: false\n", 7, 22), Ok(want.to_owned()));
    }

    #[test]
    fn poll_true_keeps_its_line_and_comment() {
        let out = edit_checked("telegram:\n  poll: true # keep\n  enabled: false\n", 7, 22).unwrap();
        assert!(out.lines().any(|l| l == "  poll: true # keep"), "{out}");
        assert_eq!(out.matches("poll").count(), 1);
    }

    #[test]
    fn crlf_is_kept_when_poll_is_added() {
        let want = "telegram:\r\n  enabled: true\r\n  user_id: 7\r\n  chat_id: 22\r\n  poll: true\r\n  x: 1\r\n";
        assert_eq!(edit_checked("telegram:\r\n  poll: false\r\n  x: 1\r\n", 7, 22), Ok(want.to_owned()));
    }

    #[test]
    fn a_tab_in_the_indent_is_refused() {
        assert_eq!(edit_checked("telegram:\n\tpoll: true\n", 7, 22), Err(NotBlock));
    }

    #[test]
    fn a_missing_final_newline_stays_missing() {
        let want = "telegram:\n  enabled: true\n  user_id: 7\n  chat_id: 22\n  poll: true";
        assert_eq!(edit_checked("telegram:\n  poll: true", 7, 22), Ok(want.to_owned()));
    }

    #[test]
    fn no_block_appends_one() {
        let want = "telegram:\n  enabled: true\n  user_id: 7\n  chat_id: 22\n  poll: true\n";
        assert_eq!(edit_checked("", 7, 22), Ok(want.to_owned()));
        assert_eq!(edit_checked("# note\n", 7, 22), Ok(format!("# note\n{want}")));
    }

    #[test]
    fn a_flow_block_is_refused_by_the_checked_edit() {
        assert_eq!(edit_checked("telegram: {enabled: true}\n", 7, 22), Err(NotBlock));
    }

    #[test]
    fn a_flow_block_is_refused() {
        assert_eq!(set_keys("telegram: {enabled: true}\n", &[p("chat_id", "2")]), Err(NotBlock));
    }

    #[test]
    fn the_file_mode_is_kept() {
        let dir = crate::testdir::TestDir::new();
        let file = dir.0.join("config.yaml");
        fs::write(&file, "a: 1\n").unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o640)).unwrap();
        write_keep_mode(&file, "a: 2\n").unwrap();
        assert_eq!(fs::read_to_string(&file).unwrap(), "a: 2\n");
        assert_eq!(fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o640);
        let fresh = dir.0.join("new.yaml");
        write_keep_mode(&fresh, "b: 1\n").unwrap();
        assert_eq!(fs::metadata(&fresh).unwrap().permissions().mode() & 0o777, 0o600);
    }
}
