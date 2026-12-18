use super::*;
use crate::testdir::TestDir;
use lobstah_database::MemoryStore;
use std::os::unix::fs::MetadataExt;

mod bet;
mod history;
mod list;
mod prompt;
mod related;
mod star;

fn state_with(titles: &[&str]) -> State {
    let tasks = Tasks::new(
        Box::new(MemoryStore::default()),
        Box::new(NoTmux),
        Box::new(SystemClock),
        Box::new(UuidSource),
        LaunchConfig {
            exe: "/x/lobstah".to_owned(),
            claude_path: "claude".to_owned(),
            settings_path: "/s.json".to_owned(),
            socket: "/x".to_owned(),
        },
    );
    let state = State::new(tasks, Path::new("/run/x.sock"));
    for title in titles {
        let r = ask(&state, "task.create", &json!({"origin": "desktop", "cwd": format!("/w/{title}")}));
        assert!(r.error.is_none(), "{r:?}");
    }
    state
}

struct NoTmux;

impl lobstah_tasks::Tmux for NoTmux {
    fn create_session(&self, _: &lobstah_tasks::SessionSpec) -> Result<(), AppError> {
        Ok(())
    }

    fn has_session(&self, _: &lobstah_core::ids::SessionName) -> Result<bool, AppError> {
        Ok(false)
    }

    fn kill_session(&self, _: &lobstah_core::ids::SessionName) -> Result<(), AppError> {
        Ok(())
    }

    fn list_sessions(&self) -> Result<Vec<lobstah_tasks::LiveSession>, AppError> {
        Ok(Vec::new())
    }

    fn send_line(&self, _: &lobstah_core::ids::SessionName, _: &str) -> Result<(), AppError> {
        Ok(())
    }

    fn paste_text(&self, _: &lobstah_core::ids::SessionName, _: &str) -> Result<(), lobstah_tasks::PasteError> {
        Ok(())
    }

    fn send_key(&self, _: &lobstah_core::ids::SessionName, _: lobstah_tasks::Key) -> Result<(), AppError> {
        Ok(())
    }
}

fn ask(state: &State, method: &str, params: &Value) -> Response {
    let frame = json!({"v": 1, "id": "5", "method": method, "params": params}).to_string();
    respond(state, frame.as_bytes())
}

fn code(response: &Response) -> Option<ErrorCode> {
    response.error.as_ref().map(|e| e.code)
}

#[test]
fn second_lock_holder_is_refused_until_the_first_drops() {
    let dir = TestDir::new();
    let path = dir.0.join(LOCK_NAME);
    let first = try_lock(&path).unwrap();
    assert!(matches!(try_lock(&path), Err(DaemonError::AlreadyRunning)));
    drop(first);
    let again = (0..40).find_map(|_| {
        let got = try_lock(&path).ok();
        if got.is_none() {
            std::thread::sleep(Duration::from_millis(50));
        }
        got
    });
    assert!(again.is_some());
}

#[test]
fn the_state_dir_is_created_with_mode_0700() {
    let dir = TestDir::new();
    let target = dir.0.join("a").join("state");
    ensure_state_dir(&target).unwrap();
    assert_eq!(fs::metadata(&target).unwrap().mode() & 0o777, 0o700);
}

#[test]
fn a_wider_state_dir_that_we_own_is_tightened_to_0700() {
    let dir = TestDir::new();
    let target = dir.0.join("state");
    fs::create_dir(&target).unwrap();
    fs::set_permissions(&target, Permissions::from_mode(0o755)).unwrap();
    ensure_state_dir(&target).unwrap();
    assert_eq!(fs::metadata(&target).unwrap().mode() & 0o777, 0o700);
}

#[test]
fn removing_a_missing_socket_is_fine_and_removing_a_present_one_works() {
    let dir = TestDir::new();
    let path = dir.0.join("s.sock");
    remove_socket(&path).unwrap();
    File::create(&path).unwrap();
    remove_socket(&path).unwrap();
    assert!(!path.exists());
}

#[test]
fn attach_resumes_a_task_whose_session_is_gone_and_maps_errors() {
    let s = state_with(&["one"]);
    let v = ask(&s, "task.attach", &json!({"selector": "one"})).result.unwrap();
    assert_eq!(v["resumed"], true);
    assert!(v["tmux_session"].as_str().is_some() && v["runtime_id"].as_str().is_some());
    assert_eq!(code(&ask(&s, "task.attach", &json!({"selector": "nope"}))), Some(ErrorCode::TaskNotFound));
    assert_eq!(task_of(&s, "one")["recovery"], "NONE");
}

#[test]
fn ping_reports_identity() {
    let r = ask(&state_with(&[]), "daemon.ping", &json!({}));
    let result = r.result.unwrap();
    assert_eq!(result["pid"], std::process::id());
    assert_eq!(result["socket"], "/run/x.sock");
    assert_eq!(result["version"], env!("CARGO_PKG_VERSION"));
    assert!(result["started_at"].as_str().unwrap().ends_with('Z'));
    assert_eq!(r.id, "5");
}

#[test]
fn create_list_get_and_rename_round_trip() {
    let s = state_with(&["alpha", "beta"]);
    let list = ask(&s, "task.list", &json!({})).result.unwrap();
    let tasks = list["tasks"].as_array().unwrap();
    assert_eq!(tasks.len(), 2);
    assert_eq!(tasks[0]["lifecycle"], "OPEN");
    assert_eq!(tasks[0]["title"], "alpha");
    let short = tasks[0]["short_id"].as_str().unwrap();
    let got = ask(&s, "task.get", &json!({"selector": short})).result.unwrap();
    assert_eq!(got["task"]["id"], tasks[0]["id"]);
    let renamed = ask(&s, "task.rename", &json!({"selector": "beta", "title": "gamma"})).result.unwrap();
    assert_eq!(renamed["title"], "gamma");
    assert_eq!(ask(&s, "task.list", &json!({})).result.unwrap()["tasks"][1]["title"], "gamma");
}

#[test]
fn create_returns_the_ids_and_the_session_name() {
    let r = ask(&state_with(&[]), "task.create", &json!({"origin": "x", "cwd": "/w/p", "initial_prompt": "hi"}));
    let result = r.result.unwrap();
    assert_eq!(result["task_id"].as_str().unwrap().len(), 36);
    assert_eq!(result["runtime_id"].as_str().unwrap().len(), 36);
    assert!(result["tmux_session"].as_str().unwrap().starts_with("lb-"));
}

#[test]
fn an_initial_prompt_field_is_accepted_and_queued() {
    let s = state_with(&[]);
    let r = ask(&s, "task.create", &json!({"origin": "x", "cwd": "/w/p", "initial_prompt": "hi", "extra": 1}));
    assert!(r.error.is_none());
    let listed = ask(&s, "task.list", &json!({})).result.unwrap();
    assert_eq!(listed["tasks"].as_array().unwrap().len(), 1);
    assert_eq!(prompt::pending(&s, r.result.as_ref().unwrap()["task_id"].as_str().unwrap()), 1);
    assert!(listed["tasks"][0].get("initial_prompt").is_none());
}

#[test]
fn selector_and_bad_params_map_to_wire_codes() {
    let s = state_with(&["q1", "q2"]);
    let get = |sel: &str| code(&ask(&s, "task.get", &json!({"selector": sel})));
    assert_eq!(get("zz"), Some(ErrorCode::TaskNotFound));
    assert_eq!(get("q"), Some(ErrorCode::AmbiguousTask));
    assert_eq!(get("q1"), None);
    assert_eq!(
        code(&ask(&s, "task.rename", &json!({"selector": "q1", "title": " "}))),
        Some(ErrorCode::InvalidRequest)
    );
    assert_eq!(code(&ask(&s, "task.rename", &json!({"selector": 4}))), Some(ErrorCode::InvalidRequest));
    assert_eq!(code(&ask(&s, "task.create", &json!({}))), Some(ErrorCode::InvalidRequest));
}

#[test]
fn lifecycle_methods_change_state_and_report_repeats() {
    let s = state_with(&["one", "two"]);
    let lifecycle =
        |sel: &str| ask(&s, "task.get", &json!({"selector": sel})).result.unwrap()["task"]["lifecycle"].clone();
    let done = ask(&s, "task.complete", &json!({"selector": "one"})).result.unwrap();
    assert_eq!((done["title"].as_str(), done["already_done"].as_bool()), (Some("one"), Some(false)));
    assert_eq!(lifecycle("one"), "DONE");
    assert_eq!(ask(&s, "task.complete", &json!({"selector": "one"})).result.unwrap()["already_done"], true);
    let reopened = ask(&s, "task.reopen", &json!({"selector": "one"})).result.unwrap();
    assert_eq!(reopened["already_open"], false);
    assert_eq!(lifecycle("one"), "OPEN");
    assert_eq!(ask(&s, "task.archive", &json!({"selector": "two"})).result.unwrap()["already_archived"], false);
    assert_eq!(ask(&s, "task.archive", &json!({"selector": "two"})).result.unwrap()["already_archived"], true);
    assert_eq!(lifecycle("two"), "ARCHIVED");
    let hidden = ask(&s, "task.list", &json!({})).result.unwrap();
    assert_eq!(hidden["tasks"].as_array().map(Vec::len), Some(1));
}

#[test]
fn done_on_an_archived_task_and_bad_selectors_map_to_wire_codes() {
    let s = state_with(&["alpha one", "alpha two"]);
    ask(&s, "task.archive", &json!({"selector": "alpha one"}));
    let done = |sel: &str| code(&ask(&s, "task.complete", &json!({"selector": sel})));
    assert_eq!(done("alpha one"), Some(ErrorCode::InvalidTransition));
    assert_eq!(done("alpha"), Some(ErrorCode::AmbiguousTask));
    assert_eq!(done("zzz"), Some(ErrorCode::TaskNotFound));
    assert_eq!(code(&ask(&s, "task.reopen", &json!({}))), Some(ErrorCode::InvalidRequest));
}

#[test]
fn delete_previews_until_confirmed() {
    let s = state_with(&["one", "two"]);
    let preview = ask(&s, "task.delete", &json!({"selector": "one"})).result.unwrap();
    assert_eq!(preview["needs_confirmation"], true);
    assert!(preview.get("working").is_none(), "{preview}");
    let all = || ask(&s, "task.list", &json!({"all": true})).result.unwrap()["tasks"].as_array().map(Vec::len);
    assert_eq!(all(), Some(2));
    let no = ask(&s, "task.delete", &json!({"selector": "one", "confirm": false})).result.unwrap();
    assert_eq!(no["needs_confirmation"], true);
    assert_eq!(all(), Some(2));
    let one = task_of(&s, "one")["id"].as_str().unwrap().to_owned();
    let gone = ask(&s, "task.delete", &json!({"selector": one, "confirm": true})).result.unwrap();
    assert_eq!(gone["title"], "one");
    assert!(gone.get("needs_confirmation").is_none());
    assert_eq!(all(), Some(1));
    assert_eq!(
        code(&ask(&s, "task.delete", &json!({"selector": one, "confirm": true}))),
        Some(ErrorCode::TaskNotFound)
    );
}

#[test]
fn settings_default_and_override() {
    let none = Settings::resolve(|_| None);
    assert_eq!((none.tmux_socket.as_str(), none.claude_path.as_str()), ("lobstah", "claude"));
    let set = Settings::resolve(|n| (n != "LOBSTAH_CLAUDE_PATH").then(|| format!("v-{n}")));
    assert_eq!((set.tmux_socket.as_str(), set.claude_path.as_str()), ("v-LOBSTAH_TMUX_SOCKET", "claude"));
}

#[test]
fn unknown_method_and_wrong_version_are_refused() {
    let s = state_with(&[]);
    assert_eq!(code(&ask(&s, "nope", &json!({}))), Some(ErrorCode::UnknownMethod));
    let r = respond(&s, br#"{"v":2,"id":"9","method":"daemon.ping"}"#);
    assert_eq!((code(&r), r.id.as_str()), (Some(ErrorCode::ProtocolVersion), ""));
}

#[test]
fn every_app_error_has_its_own_code() {
    assert_eq!(code_for(&AppError::NotFound), ErrorCode::TaskNotFound);
    assert_eq!(code_for(&AppError::Ambiguous), ErrorCode::AmbiguousTask);
    assert_eq!(code_for(&AppError::InvalidInput("x")), ErrorCode::InvalidRequest);
    assert_eq!(code_for(&AppError::InvalidTransition), ErrorCode::InvalidTransition);
    assert_eq!(code_for(&AppError::Storage), ErrorCode::Internal);
    assert_eq!(code_for(&AppError::Runtime), ErrorCode::Internal);
    assert_eq!(code_for(&AppError::Working), ErrorCode::ConfirmationRequired);
}

fn hook(s: &State, task: &Value, name: &str) -> Response {
    let event = json!({"hook_event_name": name, "session_id": task["claude_session_id"]});
    ask(s, "hook.event", &json!({"task_id": task["id"], "runtime_id": "", "event": event}))
}

fn task_of(s: &State, selector: &str) -> Value {
    ask(s, "task.get", &json!({"selector": selector})).result.unwrap()["task"].clone()
}

#[test]
fn hook_events_move_the_runtime_and_the_turn() {
    let s = state_with(&["one"]);
    let task = task_of(&s, "one");
    assert_eq!((task["runtime"].as_str(), task["turn"].as_str()), (Some("STARTING"), Some("NEW")));
    assert_eq!(hook(&s, &task, "SessionStart").result.unwrap(), json!({"output": {}}));
    assert_eq!(task_of(&s, "one")["runtime"], "LIVE");
    assert!(hook(&s, &task, "UserPromptSubmit").error.is_none());
    assert_eq!(task_of(&s, "one")["turn"], "WORKING");
    assert!(hook(&s, &task, "Stop").error.is_none());
    assert_eq!(task_of(&s, "one")["turn"], "WAITING");
    assert!(hook(&s, &task, "SomethingNew").error.is_none());
    assert_eq!(task_of(&s, "one")["turn"], "WAITING");
}

#[test]
fn a_hook_for_an_unknown_task_or_without_a_name_is_refused() {
    let s = state_with(&["one"]);
    let event = json!({"hook_event_name": "Stop", "session_id": "x"});
    let missing = ask(&s, "hook.event", &json!({"task_id": "nope", "runtime_id": "nope", "event": event}));
    assert_eq!(code(&missing), Some(ErrorCode::TaskNotFound));
    let nameless = ask(&s, "hook.event", &json!({"task_id": "x", "event": {"session_id": "x"}}));
    assert_eq!(code(&nameless), Some(ErrorCode::InvalidRequest));
    assert_eq!(code(&ask(&s, "hook.event", &json!({"task_id": "x"}))), Some(ErrorCode::InvalidRequest));
}

#[test]
fn a_working_task_needs_force_to_finish_or_delete() {
    let s = state_with(&["kilo", "mike", "nova"]);
    for name in ["kilo", "mike", "nova"] {
        let task = task_of(&s, name);
        hook(&s, &task, "SessionStart");
        hook(&s, &task, "UserPromptSubmit");
    }
    for method in ["task.complete", "task.archive"] {
        let refused = ask(&s, method, &json!({"selector": "kilo"}));
        assert_eq!(code(&refused), Some(ErrorCode::ConfirmationRequired), "{method}");
        assert_eq!(task_of(&s, "kilo")["lifecycle"], "OPEN");
    }
    let id_of = |name: &str| task_of(&s, name)["id"].as_str().unwrap().to_owned();
    let short = ask(&s, "task.delete", &json!({"selector": "kilo", "confirm": true}));
    assert_eq!(code(&short), Some(ErrorCode::InvalidRequest));
    let refused = ask(&s, "task.delete", &json!({"selector": id_of("kilo"), "confirm": true}));
    assert_eq!(code(&refused), Some(ErrorCode::ConfirmationRequired));
    let preview = ask(&s, "task.delete", &json!({"selector": "kilo"})).result.unwrap();
    assert_eq!((&preview["needs_confirmation"], &preview["working"]), (&json!(true), &json!(true)));

    assert!(ask(&s, "task.complete", &json!({"selector": "kilo", "force": true})).error.is_none());
    assert!(ask(&s, "task.archive", &json!({"selector": "mike", "force": true})).error.is_none());
    assert!(
        ask(&s, "task.delete", &json!({"selector": id_of("nova"), "confirm": true, "force": true})).error.is_none()
    );
    let after = ask(&s, "task.delete", &json!({"selector": "kilo"})).result.unwrap();
    assert!(after.get("working").is_none(), "{after}");
    let done = task_of(&s, "kilo");
    assert_eq!((done["lifecycle"].as_str(), done["runtime"].as_str()), (Some("DONE"), Some("NONE")));
    assert_eq!(task_of(&s, "mike")["runtime"], "NONE");
}

#[test]
fn the_delete_report_has_the_folder_the_session_and_the_turn() {
    let s = state_with(&["one"]);
    let before = ask(&s, "task.delete", &json!({"selector": "one"})).result.unwrap();
    assert_eq!((&before["folder_exists"], &before["task_path"]), (&json!(false), &json!("")));
    assert_eq!((&before["live"], &before["lifecycle"]), (&json!(false), &json!("OPEN")));
    assert!(before["created_at"].is_string() && before.get("working").is_none(), "{before}");
    let id = before["task_id"].as_str().unwrap();
    let removed = ask(&s, "task.delete", &json!({"selector": id, "confirm": true})).result.unwrap();
    assert_eq!(removed["task_id"], id);
    assert_eq!(code(&ask(&s, "task.delete", &json!({"selector": id}))), Some(ErrorCode::TaskNotFound));
}

#[test]
fn the_reminder_view_omits_empty_fields_and_strips_the_wrapper() {
    let s = state_with(&["rem"]);
    let due = "2099-01-02T03:04:00Z";
    let made = ask(&s, "reminder.create", &json!({"selector": "rem", "prompt": "  check it  ", "due_at": due}));
    let view = made.result.unwrap();
    assert_eq!((&view["prompt"], &view["due_at"]), (&json!("check it"), &json!(due)), "{view}");
    for key in ["id", "short_id", "task_id", "created_at", "task_short_id"] {
        assert!(view[key].as_str().is_some_and(|t| !t.is_empty()), "{key} in {view}");
    }
    for key in ["fired_at", "fired_via", "cancelled", "recur"] {
        assert!(view.get(key).is_none(), "{key} in {view}");
    }
    assert!(!view.to_string().contains("scheduled reminder"), "{view}");
    let recurring =
        json!({"selector": "rem", "prompt": "again", "due_at": "2099-01-03T00:00:00Z", "recur": "daily:09:30"});
    assert_eq!(ask(&s, "reminder.create", &recurring).result.unwrap()["recur"], "daily:09:30");
    let listed = ask(&s, "reminder.list", &json!({})).result.unwrap();
    let prompts: Vec<&Value> = listed["reminders"].as_array().unwrap().iter().map(|v| &v["prompt"]).collect();
    assert_eq!(prompts, [&json!("check it"), &json!("again")]);
    let id = view["id"].as_str().unwrap();
    assert!(ask(&s, "reminder.cancel", &json!({"id": id})).error.is_none());
    let rest = ask(&s, "reminder.list", &json!({"all": true})).result.unwrap();
    assert_eq!(rest["reminders"].as_array().unwrap().len(), 1, "{rest}");
    assert_eq!(code(&ask(&s, "reminder.cancel", &json!({"id": id}))), Some(ErrorCode::AlreadyResolved));
}

/// A folder with a config file that turns the identity on and a workspace with an identity file.
fn start_folder(dir: &Path) -> PathBuf {
    let cfg = dir.join("home/.config/lobstah");
    let ws = dir.join("home/ws");
    std::fs::create_dir_all(&cfg).unwrap();
    std::fs::create_dir_all(&ws).unwrap();
    std::fs::write(cfg.join("config.yaml"), format!("agent:\n  identity: true\n  workspace: {}\n", ws.display()))
        .unwrap();
    std::fs::write(ws.join("IDENTITY.md"), "- Name: Pat Test").unwrap();
    cfg
}

fn start_reply(s: &State) -> Value {
    let task = task_of(s, "one");
    hook(s, &task, "SessionStart").result.unwrap()
}

#[test]
fn session_start_has_no_context_without_start_facts() {
    let dir = TestDir::new();
    let _folder = start_folder(&dir.0);
    let s = state_with(&["one"]);
    assert_eq!(start_reply(&s), json!({"output": {}}));
}

#[test]
fn session_start_reads_the_context_from_the_stored_folder() {
    let dir = TestDir::new();
    let cfg = start_folder(&dir.0);
    let facts = StartFacts::capture(&cfg, |name| (name == "TZ").then(String::new));
    let s = state_with(&["one"]).with_start_facts(facts);
    let reply = start_reply(&s);
    let text = reply["output"]["hookSpecificOutput"]["additionalContext"].as_str().unwrap_or_default();
    assert!(text.contains("Pat Test"), "{reply}");
}
