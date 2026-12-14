//! `lobstah new --resume <id>`: the task adopts an existing Claude session (PARITY C6.1).

use serde_json::{Value, json};

use crate::run_cmd::Usage;
use lobstah_core::ids::ClaudeSessionId;

/// Refuses an id that is not a Claude session UUID.
pub(crate) fn check(id: &str) -> Result<(), Usage> {
    ClaudeSessionId::parse(id.trim())
        .map(|_| ())
        .map_err(|_| Usage::new("--resume needs a Claude session id: a UUID like cad99558-ba6a-4ac7-bb00-ab7221f2bd56"))
}

/// The `task.create` params with the adopted session id added when there is one.
pub(crate) fn with_adopt(base: Value, adopt: Option<&str>) -> Value {
    let mut params = base; // no-mut: the id is added to the params
    if let Some(id) = adopt {
        params["adopt_session_id"] = json!(id.trim());
    }
    params
}

/// The line for stderr after the task exists.
pub(crate) fn line(short_id: &str, session: &str) -> String {
    format!("lobstah: task {short_id} adopted Claude session {}", session.trim())
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "cad99558-ba6a-4ac7-bb00-ab7221f2bd56";

    #[test]
    fn only_a_uuid_is_accepted() {
        assert!(check(ID).is_ok());
        for bad in ["", "abc", "x", "cad99558-ba6a-4ac7-bb00-ab7221f2bd5"] {
            assert!(check(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn the_params_carry_the_id_only_when_adopting() {
        let base = json!({"cwd": "/w"});
        assert_eq!(with_adopt(base.clone(), None), base);
        assert_eq!(with_adopt(base, Some(ID))["adopt_session_id"], ID);
    }

    #[test]
    fn the_line_names_the_task_and_the_session() {
        assert_eq!(line("ab12cd", ID), format!("lobstah: task ab12cd adopted Claude session {ID}"));
    }

    fn run_new(args: &[&str]) -> (std::process::ExitCode, String) {
        let owned: Vec<String> = args.iter().map(|a| (*a).to_owned()).collect();
        let (out, err) = (crate::output::sink::Sink::default(), crate::output::sink::Sink::default());
        let code = crate::cli::run(&owned, &Default::default(), &mut std::io::empty(), &mut &out, &mut &err);
        (code, err.text())
    }

    #[test]
    fn a_bad_id_exits_2_before_any_daemon_call_in_both_forms() {
        for args in [&["new", "--resume", "x"][..], &["new", "--resume=x"]] {
            let (code, err) = run_new(args);
            assert_eq!(code, std::process::ExitCode::from(2), "{args:?}");
            assert!(err.starts_with("lobstah: --resume needs a Claude session id"), "{err}");
        }
    }
}
