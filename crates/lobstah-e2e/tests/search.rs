//! Stage 22: the search index and `search.reindex`, `search.query`, `search.tasks` (SPEC 72.1 to 72.7).
//! Every case runs in the sandbox, with a tasks root inside it. Turns come from hook events, documents from files.
//! The cases skip when `LOBSTAH_BIN` is unset or `LOBSTAH_ACC_ORIGINAL=1`: the Go original has other RPC details.

#![expect(clippy::unwrap_used, reason = "tests may unwrap")]

mod common;

use lobstah_e2e::Sandbox;
use serde_json::{Value, json};
use std::io::Write;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const LIMIT: Duration = Duration::from_secs(20);
/// The throttle is 1 second on a clock with whole seconds. 1.1 seconds always clears it.
const THROTTLE: Duration = Duration::from_millis(1100);

macro_rules! with_sandbox {
    ($sb:ident, $root:ident, $body:block) => {{
        let Some(bin) = common::bin() else { return };
        if lobstah_e2e::original() {
            let _ = std::io::stderr().write_all(b"skipped: LOBSTAH_ACC_ORIGINAL=1\n");
            return;
        }
        let $sb = common::sandbox(&bin);
        let _argv_log = $sb.install_fake_claude().unwrap();
        let $root = root(&$sb);
        let _d = common::started(&$sb);
        $body
    }};
}

struct Task {
    id: String,
    runtime_id: String,
    sid: String,
}

// no-mut: the polled closure may keep state
fn poll<T>(what: &str, mut f: impl FnMut() -> Option<T>) -> T {
    let start = Instant::now();
    loop {
        if let Some(v) = f() {
            return v;
        }
        assert!(start.elapsed() < LIMIT, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// The tasks root inside the sandbox, with the config written before the daemon starts.
fn root(sb: &Sandbox) -> PathBuf {
    let root = sb.root().join("tasks-root");
    sb.assert_inside(&root).unwrap();
    std::fs::create_dir(&root).unwrap();
    let cfg = sb.root().join("c");
    std::fs::create_dir_all(&cfg).unwrap();
    let text = format!("workspace:\n  tasks: {}\n  task_directory: '{{slug}}'\n", root.display());
    std::fs::write(cfg.join("config.yaml"), text).unwrap();
    root
}

fn view(sb: &Sandbox, id: &str) -> Option<Value> {
    let r = sb.rpc("task.list", &json!({"all": true})).unwrap();
    r["tasks"].as_array()?.iter().find(|t| t["id"] == id).cloned()
}

fn hook(sb: &Sandbox, t: &Task, payload: &Value) {
    assert_eq!(sb.hook(&t.id, &t.runtime_id, payload).unwrap(), Some(0));
}

/// A task with a live session.
fn create(sb: &Sandbox, name: &str) -> Task {
    let cwd = sb.root().join("w").join(name);
    std::fs::create_dir_all(&cwd).unwrap();
    let r = sb.rpc("task.create", &json!({"origin": "desktop", "cwd": cwd.to_string_lossy()})).unwrap();
    let id = r["task_id"].as_str().unwrap().to_owned();
    let sid = poll("the session id", || view(sb, &id)?["claude_session_id"].as_str().map(str::to_owned));
    let t = Task { id, runtime_id: r["runtime_id"].as_str().unwrap().to_owned(), sid };
    let start =
        json!({"hook_event_name": "SessionStart", "session_id": t.sid, "transcript_path": "", "source": "startup"});
    hook(sb, &t, &start);
    poll("LIVE", || (view(sb, &t.id)?["runtime"] == "LIVE").then_some(()));
    t
}

fn prompt(sb: &Sandbox, t: &Task, text: &str) {
    hook(sb, t, &json!({"hook_event_name": "UserPromptSubmit", "session_id": t.sid, "prompt": text}));
}

fn stop(sb: &Sandbox, t: &Task, reply: &str) {
    hook(sb, t, &json!({"hook_event_name": "Stop", "session_id": t.sid, "last_assistant_message": reply}));
}

/// One finished turn.
fn turn(sb: &Sandbox, t: &Task, p: &str, r: &str) {
    prompt(sb, t, p);
    stop(sb, t, r);
}

fn q(sb: &Sandbox, query: &str) -> Value {
    sb.rpc("search.query", &json!({"query": query})).unwrap()
}

fn hits(v: &Value) -> Vec<Value> {
    v["hits"].as_array().cloned().unwrap_or_default()
}

fn kinds(v: &Value) -> Vec<String> {
    hits(v).iter().map(|h| h["kind"].as_str().unwrap().to_owned()).collect()
}

/// Waits out the throttle, then queries.
fn later(sb: &Sandbox, query: &str) -> Value {
    std::thread::sleep(THROTTLE);
    q(sb, query)
}

fn doc(root: &Path, folder: &str, file: &str, text: &str) -> PathBuf {
    let dir = root.join(folder);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(file);
    std::fs::write(&path, text).unwrap();
    path
}

/// Every entry under `dir` with its type, size, modified time and link target.
fn tree(dir: &Path) -> Vec<String> {
    let mut out = Vec::new(); // no-mut: the walk appends
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        let m = std::fs::symlink_metadata(e.path()).unwrap();
        let target = std::fs::read_link(e.path()).ok();
        out.push(format!(
            "{} {:?} {} {:?} {:?}",
            e.path().display(),
            m.file_type(),
            m.len(),
            m.modified().unwrap(),
            target
        ));
        if m.is_dir() {
            out.extend(tree(&e.path()));
        }
    }
    out.sort();
    out
}

fn daemon_logs(sb: &Sandbox) -> String {
    let mut all = String::new(); // no-mut: the text grows
    for e in std::fs::read_dir(sb.root()).unwrap().flatten() {
        if e.file_name().to_string_lossy().starts_with("daemon") {
            all.push_str(&std::fs::read_to_string(e.path()).unwrap_or_default());
        }
    }
    all
}

#[test]
fn q01_never_built_reports_an_empty_index() {
    with_sandbox!(sb, _root, {
        let r = q(&sb, "anything");
        assert_eq!(r, json!({"index_empty": true}));
        let t = sb.rpc("search.tasks", &json!({"query": "anything"})).unwrap();
        assert_eq!(t, json!({"index_empty": true}));
    });
}

#[test]
fn q02_a_finished_turn_is_found_by_prompt_and_reply_and_an_open_turn_is_not() {
    with_sandbox!(sb, _root, {
        let t = create(&sb, "a");
        turn(&sb, &t, "please inspect the zanzibar module", "the quokka handler was slow");
        prompt(&sb, &t, "an open turn about narwhals");
        let by_prompt = q(&sb, "zanzibar");
        assert_eq!(kinds(&by_prompt), ["prompt"]);
        let h = &hits(&by_prompt)[0];
        assert!(h.get("path").is_none() && h["score"].as_f64().unwrap() > 0.0 && h.get("title").is_some());
        assert_eq!(by_prompt["index_rows"], 2);
        assert!(by_prompt["rebuilt_at"].as_str().is_some() && by_prompt.get("index_empty").is_none());
        assert_eq!(kinds(&q(&sb, "quokka")), ["reply"]);
        assert!(hits(&q(&sb, "narwhals")).is_empty());
        assert!(q(&sb, "narwhals").get("hits").is_none(), "an empty hit list is left out");
        stop(&sb, &t, "narwhals are fine");
        assert_eq!(kinds(&later(&sb, "narwhals")), ["prompt"]);
    });
}

#[test]
fn q03_stemming_keys_phrases_operators_and_prefix() {
    with_sandbox!(sb, _root, {
        let t = create(&sb, "a");
        turn(&sb, &t, "the database migration for AB-1234 is late", "lemon sorbet recipe");
        let u = create(&sb, "b");
        turn(&sb, &u, "tomato soup", "basil and garlic");
        let n = |query: &str| hits(&q(&sb, query)).len();
        assert_eq!(n("migrating"), 1, "stemming");
        assert_eq!(n("AB-1234"), 1, "ticket key");
        assert_eq!(n("\"migration for\""), 1, "phrase");
        assert_eq!(n("\"migration late\""), 0, "phrase order");
        assert_eq!(n("lemon AND sorbet"), 1);
        assert_eq!(n("lemon AND basil"), 0);
        assert_eq!(n("lemon OR basil"), 2);
        assert_eq!(n("tomato NOT soup"), 0);
        assert_eq!(n("tomato NOT lemon"), 1);
        assert_eq!(n("(lemon OR basil) AND garlic"), 1);
        assert_eq!(n("migr*"), 1, "prefix");
        assert_eq!(n("AB-12*"), 1, "prefix on a key");
    });
}

#[test]
fn q04_a_bad_query_is_an_invalid_request_with_the_spec_message() {
    with_sandbox!(sb, _root, {
        let t = create(&sb, "a");
        turn(&sb, &t, "hello world", "bye");
        let e = sb.rpc("search.query", &json!({"query": "\"unterminated"})).unwrap_err();
        assert_eq!(e.code, "INVALID_REQUEST", "{e:?}");
        assert!(e.message.starts_with("\"\\\"unterminated\" is not a valid search: "), "{}", e.message);
        assert!(e.message.ends_with(" (AND, OR, NOT and \"quoted phrases\" are supported)"), "{}", e.message);
        assert!(!e.message.contains("fts5:"));
        let e = sb.rpc("search.query", &json!({"query": "   "})).unwrap_err();
        assert_eq!((e.code.as_str(), e.message.as_str()), ("INVALID_REQUEST", "no query"));
        let e = sb.rpc("search.tasks", &json!({"query": "a AND"})).unwrap_err();
        assert_eq!(e.code, "INVALID_REQUEST");
    });
}

#[test]
fn q05_a_prompt_outranks_a_reply_and_each_lineage_gives_one_hit() {
    with_sandbox!(sb, _root, {
        let a = create(&sb, "a");
        turn(&sb, &a, "unrelated words", "cobalt");
        let b = create(&sb, "b");
        turn(&sb, &b, "cobalt", "unrelated words");
        let r = q(&sb, "cobalt");
        assert_eq!(kinds(&r), ["prompt", "reply"]);
        let s = |i: usize| hits(&r)[i]["score"].as_f64().unwrap();
        assert!(s(0) > s(1));
        turn(&sb, &b, "cobalt again", "cobalt cobalt");
        assert_eq!(hits(&later(&sb, "cobalt")).len(), 2, "task b is one result");
    });
}

#[test]
fn q06_documents_are_found_changed_and_removed() {
    with_sandbox!(sb, root, {
        let p = doc(&root, "notes", "plan.md", "the aardvark roadmap");
        let t = create(&sb, "a");
        turn(&sb, &t, "hello", "hi");
        let r = q(&sb, "aardvark");
        let h = &hits(&r)[0];
        assert_eq!(h["kind"], "doc");
        assert_eq!((h["path"].as_str().unwrap(), h["title"].as_str().unwrap()), (p.to_str().unwrap(), "notes"));
        assert!(h["stamp"].as_str().is_some());
        std::thread::sleep(Duration::from_millis(20));
        std::fs::write(&p, "the pangolin roadmap").unwrap();
        assert!(hits(&later(&sb, "aardvark")).is_empty(), "the old text is gone");
        assert_eq!(hits(&q(&sb, "pangolin")).len(), 1);
        std::fs::write(&p, "  \n").unwrap();
        std::thread::sleep(THROTTLE);
        assert!(hits(&q(&sb, "pangolin")).is_empty(), "an emptied file loses its rows");
        std::fs::write(&p, "the ocelot roadmap").unwrap();
        assert_eq!(hits(&later(&sb, "ocelot")).len(), 1);
        std::fs::remove_file(&p).unwrap();
        assert!(hits(&later(&sb, "ocelot")).is_empty(), "a removed file is gone");
    });
}

#[test]
fn q07_dot_folders_deep_folders_other_types_and_links_are_not_indexed() {
    with_sandbox!(sb, root, {
        doc(&root, ".hidden", "a.md", "needle dotfolder");
        doc(&root, "top/deep", "a.md", "needle deepfolder");
        doc(&root, "top", "a.txt", "needle textfile");
        doc(&root, "top", "good.md", "needle goodfile");
        let outside = sb.root().join("outside");
        std::fs::create_dir(&outside).unwrap();
        std::fs::write(outside.join("o.md"), "needle outsidefile").unwrap();
        symlink(outside.join("o.md"), root.join("top").join("link.md")).unwrap();
        symlink(&outside, root.join("linked")).unwrap();
        let r = q(&sb, "needle");
        assert_eq!(hits(&r).len(), 1, "{r}");
        assert!(hits(&r)[0]["path"].as_str().unwrap().ends_with("top/good.md"));
        let r = sb.rpc("search.reindex", &json!({})).unwrap();
        assert_eq!((r["documents"].clone(), r["rows"].clone()), (json!(1), json!(1)));
    });
}

#[test]
fn q08_highlight_adds_the_marker_bytes_and_the_default_adds_none() {
    with_sandbox!(sb, root, {
        let t = create(&sb, "a");
        turn(&sb, &t, "the\nflamingo   sits\there", "ok");
        doc(&root, "f", "t.md", "a heron stands\nby the lake");
        let plain = sb.rpc("search.query", &json!({"query": "flamingo OR heron"})).unwrap();
        for h in hits(&plain) {
            let s = h["snippet"].as_str().unwrap();
            assert!(!s.contains(['\u{1}', '\u{2}', '\n', '\t']), "{s:?}");
        }
        let marked = sb.rpc("search.query", &json!({"query": "flamingo", "highlight": true})).unwrap();
        assert_eq!(hits(&marked)[0]["snippet"], "the \u{1}flamingo\u{2} sits here");
        let tasks = sb.rpc("search.tasks", &json!({"query": "flamingo"})).unwrap();
        assert!(hits(&tasks)[0]["snippet"].as_str().unwrap().contains("\u{1}flamingo\u{2}"), "tasks always mark");
    });
}

#[test]
fn q09_reindex_counts_rows_and_repeats() {
    with_sandbox!(sb, root, {
        let t = create(&sb, "a");
        turn(&sb, &t, "one", "two");
        prompt(&sb, &t, "three still open");
        doc(&root, "f", "a.md", "doc");
        doc(&root, "f", "empty.md", " ");
        let r = sb.rpc("search.reindex", &json!({})).unwrap();
        assert_eq!((r["turns"].clone(), r["documents"].clone(), r["rows"].clone()), (json!(2), json!(1), json!(3)));
        assert!(r["rebuilt_at"].as_str().is_some());
        let again = sb.rpc("search.reindex", &json!({})).unwrap();
        assert_eq!(
            (again["turns"].clone(), again["documents"].clone(), again["rows"].clone()),
            (json!(2), json!(1), json!(3))
        );
    });
}

#[test]
fn q10_tasks_map_hits_to_tasks_and_drop_hits_with_no_task() {
    with_sandbox!(sb, root, {
        let a = create(&sb, "a");
        turn(&sb, &a, "lighthouse keeper", "ok");
        doc(&root, "stray-folder", "x.md", "lighthouse beam");
        let r = sb.rpc("search.tasks", &json!({"query": "lighthouse"})).unwrap();
        let list = hits(&r);
        assert_eq!(list.len(), 1, "the stray folder maps to no task: {r}");
        assert_eq!(
            (list[0]["task_id"].as_str().unwrap(), list[0]["kind"].as_str().unwrap()),
            (a.id.as_str(), "prompt")
        );
        assert!(list[0].get("path").is_none() && list[0]["score"].as_f64().is_some());
        let raw = sb.rpc("search.query", &json!({"query": "lighthouse"})).unwrap();
        assert_eq!(hits(&raw).len(), 2, "search.query keeps the stray folder");
    });
}

#[test]
fn q11_a_kept_task_folder_maps_its_document_to_the_task() {
    with_sandbox!(sb, _root, {
        let t = create(&sb, "a");
        turn(&sb, &t, "something plain", "ok");
        let k = sb.rpc("task.keep", &json!({"selector": t.id})).unwrap();
        let folder = PathBuf::from(k["task_path"].as_str().unwrap());
        std::fs::write(folder.join("notes.md"), "the wolverine appendix").unwrap();
        std::thread::sleep(THROTTLE);
        let r = sb.rpc("search.tasks", &json!({"query": "wolverine", "limit": 5})).unwrap();
        let list = hits(&r);
        assert_eq!(list.len(), 1, "{r}");
        assert_eq!((list[0]["task_id"].as_str().unwrap(), list[0]["kind"].as_str().unwrap()), (t.id.as_str(), "doc"));
    });
}

#[test]
fn q12_a_second_query_inside_the_throttle_misses_a_new_turn() {
    with_sandbox!(sb, _root, {
        let t = create(&sb, "a");
        turn(&sb, &t, "first", "ok");
        assert_eq!(hits(&q(&sb, "first")).len(), 1);
        // A second boundary between the calls would clear the throttle by chance, so the case tries again.
        let seen = (0..5).any(|i| {
            let word = format!("zeppelin{i}");
            turn(&sb, &t, &word, "ok");
            let early = hits(&q(&sb, &word)).is_empty();
            let late = hits(&later(&sb, &word)).len() == 1;
            assert!(late, "after the throttle the turn is found");
            early
        });
        assert!(seen, "a turn added inside the throttle was never missed");
    });
}

#[test]
fn q13_indexing_leaves_the_tasks_root_unchanged() {
    with_sandbox!(sb, root, {
        doc(&root, "a", "one.md", "alpha");
        doc(&root, ".dot", "two.md", "beta");
        doc(&root, "a/deep", "three.md", "gamma");
        symlink(root.join("a"), root.join("link")).unwrap();
        let before = tree(&root);
        let t = create(&sb, "a");
        turn(&sb, &t, "alpha", "ok");
        q(&sb, "alpha");
        sb.rpc("search.reindex", &json!({})).unwrap();
        sb.rpc("search.tasks", &json!({"query": "alpha"})).unwrap();
        assert_eq!(tree(&root), before);
    });
}

#[test]
fn q14_the_daemon_log_holds_no_query_and_no_text() {
    with_sandbox!(sb, root, {
        let t = create(&sb, "a");
        turn(&sb, &t, "secret-prompt-marker-77", "secret-reply-marker-88");
        doc(&root, "f", "a.md", "secret-doc-marker-99");
        q(&sb, "secret-query-marker-11");
        let _ = sb.rpc("search.query", &json!({"query": "\"secret-bad-marker-22"}));
        sb.rpc("search.tasks", &json!({"query": "secret-prompt-marker-77"})).unwrap();
        // The daemon writes nothing at start, so the log can be empty. The files must exist, or the check proves nothing.
        let files = std::fs::read_dir(sb.root())
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with("daemon"))
            .count();
        assert!(files >= 2, "the daemon out and err files are missing");
        let log = daemon_logs(&sb);
        for m in ["marker-77", "marker-88", "marker-99", "marker-11", "marker-22"] {
            assert!(!log.contains(m), "the log holds {m}");
        }
    });
}

#[test]
fn q15_a_deleted_task_leaves_the_index_at_the_next_rebuild() {
    with_sandbox!(sb, _root, {
        let t = create(&sb, "a");
        turn(&sb, &t, "ephemeral hedgehog", "ok");
        assert_eq!(hits(&q(&sb, "hedgehog")).len(), 1);
        let ask = sb.rpc("task.delete", &json!({"selector": t.id, "confirm": true, "force": true}));
        assert!(ask.is_ok(), "{ask:?}");
        let raw = later(&sb, "hedgehog");
        assert_eq!(hits(&raw).len(), 1, "search.query still shows the turn hit");
        let tasks = sb.rpc("search.tasks", &json!({"query": "hedgehog"})).unwrap();
        assert!(hits(&tasks).is_empty(), "search.tasks drops it");
        sb.rpc("search.reindex", &json!({})).unwrap();
        assert!(hits(&q(&sb, "hedgehog")).is_empty(), "a rebuild drops the rows");
    });
}

#[test]
fn q16_no_tasks_root_means_no_documents() {
    let Some(bin) = common::bin() else { return };
    if lobstah_e2e::original() {
        return;
    }
    let sb = common::sandbox(&bin);
    let _argv_log = sb.install_fake_claude().unwrap();
    let _d = common::started(&sb);
    let t = create(&sb, "a");
    turn(&sb, &t, "hello", "ok");
    let r = sb.rpc("search.reindex", &json!({})).unwrap();
    assert_eq!((r["turns"].clone(), r["documents"].clone()), (json!(2), json!(0)));
}
