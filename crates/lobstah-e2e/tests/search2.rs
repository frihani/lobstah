//! Stage 22, more cases: the document read cap, a tasks root that does not exist (SPEC 72.3 rules 7 and 11),
//! and an index file that cannot be opened.
//! They skip when `LOBSTAH_BIN` is unset or `LOBSTAH_ACC_ORIGINAL=1`: the Go original has other RPC details.

#![expect(clippy::unwrap_used, reason = "tests may unwrap")]

mod common;

use lobstah_e2e::Sandbox;
use serde_json::{Value, json};
use std::io::Write;
use std::path::Path;

/// The most bytes of one document the index reads.
const CAP: usize = 65536;

macro_rules! with_sandbox {
    ($sb:ident, $body:block) => {{
        let Some(bin) = common::bin() else { return };
        if lobstah_e2e::original() {
            let _ = std::io::stderr().write_all(b"skipped: LOBSTAH_ACC_ORIGINAL=1\n");
            return;
        }
        let $sb = common::sandbox(&bin);
        let _argv_log = $sb.install_fake_claude().unwrap();
        $body
    }};
}

/// Writes the config that names `root` as the tasks root. The folder is not made.
fn config(sb: &Sandbox, root: &Path) {
    sb.assert_inside(root).unwrap();
    let cfg = sb.root().join("c");
    std::fs::create_dir_all(&cfg).unwrap();
    let text = format!("workspace:\n  tasks: {}\n  task_directory: '{{slug}}'\n", root.display());
    std::fs::write(cfg.join("config.yaml"), text).unwrap();
}

fn hit_count(v: &Value) -> usize {
    v["hits"].as_array().map_or(0, Vec::len)
}

#[test]
fn q17_a_document_is_read_only_up_to_65536_bytes() {
    with_sandbox!(sb, {
        let root = sb.root().join("tasks-root");
        std::fs::create_dir(&root).unwrap();
        config(&sb, &root);
        let _d = common::started(&sb);
        let mut text = String::from("# Notes\n\nearlymarkerzulu "); // no-mut: padded below
        while text.len() < CAP + 3000 {
            text.push_str("filler words go here and there\n");
        }
        text.push_str("latemarkerzulu\n");
        assert!(text.find("latemarkerzulu").unwrap() > CAP && text.len() > 65_000);
        std::fs::create_dir(root.join("f")).unwrap();
        std::fs::write(root.join("f").join("big.md"), &text).unwrap();
        let early = sb.rpc("search.query", &json!({"query": "earlymarkerzulu"})).unwrap();
        assert_eq!(hit_count(&early), 1, "{early}");
        let late = sb.rpc("search.query", &json!({"query": "latemarkerzulu"})).unwrap();
        assert_eq!(hit_count(&late), 0, "{late}");
    });
}

#[test]
fn q18_a_tasks_root_that_does_not_exist_is_an_empty_tree_and_no_error() {
    with_sandbox!(sb, {
        let root = sb.root().join("no-such-root");
        config(&sb, &root);
        let _d = common::started(&sb);
        assert!(!root.exists());
        let r = sb.rpc("search.reindex", &json!({})).unwrap();
        assert_eq!((r["turns"].clone(), r["documents"].clone()), (json!(0), json!(0)), "{r}");
        let q = sb.rpc("search.query", &json!({"query": "anything"})).unwrap();
        assert!(q.get("sync_error").is_none() && hit_count(&q) == 0, "{q}");
        assert!(!root.exists(), "the index never creates the root");
    });
}

#[test]
fn q19_an_index_file_that_cannot_be_opened_never_stops_the_daemon() {
    with_sandbox!(sb, {
        let state = sb.root().join("s");
        std::fs::create_dir_all(state.join("search.db")).unwrap();
        let d = common::started(&sb);
        d.ping().unwrap();
        sb.cli(&["list"]).unwrap();
        let cwd = sb.root().join("w").join("q19");
        std::fs::create_dir_all(&cwd).unwrap();
        sb.rpc("task.create", &json!({"origin": "desktop", "cwd": cwd.to_string_lossy()})).unwrap();
        let err = sb.rpc("search.query", &json!({"query": "anything"})).unwrap_err();
        assert_eq!(err.code, "INTERNAL", "{err:?}");
        assert!(state.join("search.db").is_dir(), "the index path was removed");
        let mut log = String::new(); // no-mut: the text grows
        for e in std::fs::read_dir(sb.root()).unwrap().flatten() {
            if e.file_name().to_string_lossy().starts_with("daemon") {
                log.push_str(&std::fs::read_to_string(e.path()).unwrap_or_default());
            }
        }
        assert_eq!(log.matches("lobstah: search is not available: the index could not be opened").count(), 1, "{log}");
        assert!(!log.contains("search.db") && !log.contains(sb.root().to_str().unwrap()), "{log}");
    });
}
