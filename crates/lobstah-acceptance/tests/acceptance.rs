//! Stage 1: daemon, CLI and socket behavior that needs no task and no tmux.
//! Each test skips when `LOBSTAH_BIN` is unset.

#![expect(clippy::unwrap_used, reason = "tests may unwrap")]

mod common;

use serde_json::{Value, json};
use std::os::unix::fs::PermissionsExt;
use std::time::{Duration, Instant};

macro_rules! with_daemon {
    ($sb:ident, $d:ident, $body:block) => {{
        let Some(bin) = common::bin() else { return };
        let $sb = common::sandbox(&bin);
        let $d = common::started(&$sb);
        $body
    }};
}

fn err_code(sb: &lobstah_acceptance::Sandbox, bytes: &[u8]) -> String {
    let raw = sb.rpc_raw(bytes).unwrap();
    let v: Value = serde_json::from_slice(&raw).unwrap_or(Value::Null);
    v["error"]["code"].as_str().unwrap_or("<none>").to_owned()
}

#[test]
fn a_ping_reports_identity() {
    with_daemon!(sb, d, {
        let r = d.ping().unwrap();
        for k in ["version", "pid", "started_at", "socket"] {
            assert!(r.get(k).is_some(), "missing {k}: {r}");
        }
        assert_eq!(r["socket"], sb.socket().to_string_lossy().as_ref());
        assert_eq!(r["pid"].as_u64(), Some(u64::from(d.pid())));
    });
}

#[test]
fn b_socket_mode_is_0600() {
    with_daemon!(sb, _d, {
        let mode = std::fs::metadata(sb.socket()).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    });
}

#[test]
fn c_second_foreground_daemon_exits_1() {
    with_daemon!(sb, _d, {
        let o = sb.cli(&["daemon"]).unwrap();
        assert_eq!(o.status, Some(1));
        assert!(o.stderr.contains("a daemon is already running"), "{}", o.stderr);
    });
}

#[test]
fn d_second_detached_daemon_exits_0() {
    with_daemon!(sb, d, {
        let o = sb.cli(&["daemon", "--detached"]).unwrap();
        assert_eq!(o.status, Some(0), "{}", o.stderr);
        let again = d.ping().unwrap();
        assert_eq!(again["pid"].as_u64(), Some(u64::from(d.pid())), "the first daemon was replaced: {again}");
    });
}

#[test]
fn e_version() {
    with_daemon!(sb, _d, {
        let o = sb.cli(&["version"]).unwrap();
        assert_eq!(o.status, Some(0));
        assert!(o.stdout.starts_with("lobstah "), "{}", o.stdout);
    });
}

#[test]
fn f_list_on_empty_database() {
    with_daemon!(sb, _d, {
        let o = sb.cli(&["list"]).unwrap();
        assert_eq!(o.status, Some(0));
        assert_eq!(o.stdout, "No tasks. Run `lobstah` in a project directory to start one.\n", "stderr: {}", o.stderr);
    });
}

#[test]
fn g_list_json_is_empty() {
    with_daemon!(sb, _d, {
        let o = sb.cli(&["list", "--json"]).unwrap();
        assert_eq!(o.status, Some(0));
        assert_eq!(o.stdout, "[]\n", "stderr: {}", o.stderr);
    });
}

#[test]
fn h_unknown_command_exits_2() {
    with_daemon!(sb, _d, {
        let o = sb.cli(&["frobnicate"]).unwrap();
        assert_eq!(o.status, Some(2), "{}", o.stderr);
    });
}

#[test]
fn i_help_unknown_exits_2() {
    with_daemon!(sb, _d, {
        let o = sb.cli(&["help", "frobnicate"]).unwrap();
        assert_eq!(o.status, Some(2), "{}", o.stderr);
    });
}

#[test]
fn j_usage_error_exits_1() {
    with_daemon!(sb, _d, {
        let o = sb.cli(&["rename"]).unwrap();
        assert_eq!(o.status, Some(1));
        assert!(o.stderr.starts_with("lobstah: "), "{}", o.stderr);
    });
}

#[test]
fn k_rename_unknown_task() {
    with_daemon!(sb, _d, {
        let e = sb.rpc("task.rename", &json!({"selector": "zzzz", "title": "x"})).unwrap_err();
        assert_eq!(e.code, "TASK_NOT_FOUND", "{e:?}");
    });
}

#[test]
fn l_unknown_method() {
    with_daemon!(sb, _d, {
        let e = sb.rpc("no.such.method", &json!({})).unwrap_err();
        assert_eq!(e.code, "UNKNOWN_METHOD", "{e:?}");
        let raw = br#"{"v":1,"id":"9","method":"no.such.method","params":{}}
"#;
        assert_eq!(err_code(&sb, raw), "UNKNOWN_METHOD");
    });
}

#[test]
fn m_wrong_protocol_version() {
    with_daemon!(sb, _d, {
        let raw = br#"{"v":2,"id":"1","method":"daemon.ping","params":{}}
"#;
        assert_eq!(err_code(&sb, raw), "PROTOCOL_VERSION");
        let reply: Value = serde_json::from_slice(&sb.rpc_raw(raw).unwrap()).unwrap();
        assert_eq!(reply["id"].as_str(), Some(""), "{reply}");
    });
}

#[test]
fn n_oversize_frame() {
    with_daemon!(sb, d, {
        let big = vec![b'a'; 1024 * 1024 + 16];
        let framed = [big.as_slice(), b"\n"].concat();
        let raw = sb.rpc_raw(&framed).unwrap();
        let v: Value = serde_json::from_slice(&raw).unwrap();
        assert_eq!(v["error"]["code"], "MESSAGE_TOO_LARGE");
        assert_eq!(v["v"], 1);
        assert!(d.ping().is_ok());
    });
}

#[test]
fn o_sigterm_stops_the_daemon() {
    with_daemon!(sb, d, {
        let start = Instant::now();
        let code = d.stop().unwrap();
        assert!(start.elapsed() < Duration::from_secs(5));
        assert_eq!(code, Some(0));
        assert!(!sb.socket().exists(), "socket file left behind");
    });
}

#[test]
fn p_restart_on_the_same_sandbox() {
    with_daemon!(sb, d, {
        d.stop().unwrap();
        let again = common::started(&sb);
        assert!(again.ping().is_ok());
        let o = sb.cli(&["list", "--json"]).unwrap();
        assert_eq!(o.status, Some(0));
        assert_eq!(o.stdout, "[]\n");
    });
}
