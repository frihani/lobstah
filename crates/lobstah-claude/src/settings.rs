//! The Claude settings file that registers the hook command for every event.
//!
//! The file holds only hooks. Claude merges it over the user's own settings.

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

use serde_json::{Map, Value, json};

/// Seconds for a hook that must never stall a turn.
const FAST: u32 = 10;
/// Seconds a hook may wait for a person: eight hours. Claude's own default would end it after 600.
const INTERACTIVE: u32 = 8 * 60 * 60;
const QUESTION_TOOL: &str = "AskUserQuestion";
const OUTCOME_TOOLS: &str = "AskUserQuestion|ExitPlanMode";
const MUTATING_TOOLS: &str = "Bash|PowerShell|Write|Edit|NotebookEdit";

/// Every registration: event, optional tool matcher, timeout in seconds. Order is the file order.
const HOOKS: [(&str, Option<&str>, u32); 13] = [
    ("SessionStart", None, FAST),
    ("UserPromptSubmit", None, FAST),
    ("MessageDisplay", None, 5),
    ("Stop", None, FAST),
    ("StopFailure", None, FAST),
    ("SessionEnd", None, 1),
    ("PreToolUse", Some(QUESTION_TOOL), INTERACTIVE),
    ("PermissionRequest", None, INTERACTIVE),
    ("PostToolUse", Some(OUTCOME_TOOLS), FAST),
    ("PostToolUseFailure", Some(OUTCOME_TOOLS), FAST),
    ("PreToolUse", Some(MUTATING_TOOLS), FAST),
    ("PostToolUse", Some(MUTATING_TOOLS), FAST),
    ("PostToolUseFailure", Some(MUTATING_TOOLS), FAST),
];

/// Builds the settings value. Each hook runs `exe hook` in exec form, so no shell reads the path.
pub fn generate(exe: &str) -> Value {
    let mut hooks = Map::new(); // no-mut: filled in the loop
    for (event, matcher, timeout) in HOOKS {
        let action = json!({"type": "command", "command": exe, "args": ["hook"], "timeout": timeout});
        let group = match matcher {
            Some(m) => json!({"matcher": m, "hooks": [action]}),
            None => json!({"hooks": [action]}),
        };
        if let Value::Array(groups) = hooks.entry(event.to_owned()).or_insert_with(|| Value::Array(Vec::new())) {
            groups.push(group);
        }
    }
    json!({"hooks": hooks})
}

/// Writes the file unless its `hooks` already equal the wanted ones, so other keys a user added survive.
///
/// A file that differs is replaced whole, through a temporary file and a rename, with mode 0600.
///
/// # Errors
///
/// Fails when the file cannot be written.
pub fn ensure(path: &Path, want: &Value) -> io::Result<()> {
    if let Ok(text) = fs::read_to_string(path)
        && serde_json::from_str::<Value>(&text).is_ok_and(|have| have.get("hooks") == want.get("hooks"))
    {
        return Ok(());
    }
    let text = serde_json::to_string_pretty(want).map_err(io::Error::other)?;
    let tmp = path.with_extension(format!("json.tmp{}", std::process::id()));
    // no-mut: write_all needs &mut
    let mut file = OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&tmp)?;
    file.write_all(format!("{text}\n").as_bytes())?;
    file.sync_all()?;
    fs::rename(&tmp, path).inspect_err(|_| {
        let _ = fs::remove_file(&tmp);
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testdir::TestDir;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn every_event_runs_the_binary_in_exec_form() {
        let v = generate("/opt/lobstah");
        let hooks = v["hooks"].as_object().unwrap();
        assert_eq!(hooks.len(), 10);
        assert_eq!(
            hooks["SessionStart"],
            json!([{"hooks": [{"type": "command", "command": "/opt/lobstah", "args": ["hook"], "timeout": 10}]}])
        );
        assert_eq!(v.as_object().unwrap().len(), 1);
    }

    #[test]
    fn matchers_and_timeouts_follow_the_event() {
        let v = generate("/x");
        let pre = v["hooks"]["PreToolUse"].as_array().unwrap();
        assert_eq!(
            (pre[0]["matcher"].as_str(), pre[0]["hooks"][0]["timeout"].as_u64()),
            (Some("AskUserQuestion"), Some(28800))
        );
        assert_eq!(
            (pre[1]["matcher"].as_str(), pre[1]["hooks"][0]["timeout"].as_u64()),
            (Some(MUTATING_TOOLS), Some(10))
        );
        assert_eq!(v["hooks"]["SessionEnd"][0]["hooks"][0]["timeout"], 1);
        assert_eq!(v["hooks"]["PermissionRequest"][0]["hooks"][0]["timeout"], 28800);
    }

    #[test]
    fn a_new_file_is_private() {
        let dir = TestDir::new();
        let path = dir.0.join("s.json");
        ensure(&path, &generate("/x")).unwrap();
        assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 1);
    }

    #[test]
    fn a_matching_file_keeps_its_extra_keys_and_a_different_one_is_replaced() {
        let dir = TestDir::new();
        let path = dir.0.join("s.json");
        let want = generate("/x");
        let mut extra = want.clone(); // no-mut: add a key
        extra["user_key"] = json!("keep");
        fs::write(&path, extra.to_string()).unwrap();
        ensure(&path, &want).unwrap();
        assert!(fs::read_to_string(&path).unwrap().contains("user_key"));
        ensure(&path, &generate("/other")).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        assert!(!text.contains("user_key") && text.contains("/other"));
    }
}
