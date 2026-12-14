//! The `lobstah hook` command: Claude hook events go from stdin to the daemon.
//!
//! Hook events are the only source of truth about what Claude does.
//! The command always exits 0, so a broken daemon never blocks Claude.
//! `SessionStart` and the first `UserPromptSubmit` get hook output from the daemon reply (SPEC 15, 21):
//! the agent snapshot, the session title and the task folder, as `additionalContext`. `Stop` has none.

use std::ffi::OsString;
use std::fmt;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use serde_json::{Value, json};

use lobstah_rpc::CallError;

mod socket;
pub(crate) use socket::call_within;
pub use socket::{call_value, send_event, socket_for};

/// The RPC method that carries a hook event.
pub const METHOD: &str = "hook.event";

/// Longest time the command waits on the daemon. These events need no human answer.
pub const HOOK_TIMEOUT: Duration = Duration::from_secs(5);

/// Largest payload read from stdin. It leaves room for the request frame around it.
pub const MAX_PAYLOAD: usize = 512 * 1024;
const MAX_PAYLOAD_U64: u64 = 512 * 1024;

/// The three variables the daemon puts in the task's terminal session.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HookEnv {
    pub socket: Option<PathBuf>,
    pub task_id: String,
    pub runtime_id: String,
    /// The canonical path of this program. `main` resolves it once. `resolve` leaves it unset.
    pub exe: Option<PathBuf>,
}

impl HookEnv {
    /// Reads `LOBSTAH_SOCKET`, `LOBSTAH_TASK_ID` and `LOBSTAH_RUNTIME_ID` through `get`.
    ///
    /// An empty value counts as unset.
    pub fn resolve(get: impl Fn(&str) -> Option<OsString>) -> Self {
        let text = |name: &str| get(name).filter(|v| !v.is_empty());
        Self {
            socket: text("LOBSTAH_SOCKET").map(PathBuf::from),
            task_id: text("LOBSTAH_TASK_ID").map(|v| v.to_string_lossy().into_owned()).unwrap_or_default(),
            runtime_id: text("LOBSTAH_RUNTIME_ID").map(|v| v.to_string_lossy().into_owned()).unwrap_or_default(),
            exe: None,
        }
    }
}

/// Why an event was not delivered. The command ignores every one of them.
#[derive(Debug)]
pub enum HookError {
    /// The input is empty, too large, or not a JSON object.
    Input(&'static str),
    /// No socket in the environment and no default path.
    NoSocket,
    /// `LOBSTAH_SOCKET` is not an absolute path.
    BadSocket,
    /// The daemon did not take the event.
    Call(CallError),
}

impl fmt::Display for HookError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Input(why) => write!(f, "bad hook input: {why}"),
            Self::NoSocket => f.write_str("no daemon socket"),
            Self::BadSocket => f.write_str("the daemon socket path is not absolute"),
            Self::Call(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for HookError {}

/// Reads one JSON object from `stdin`, at most [`MAX_PAYLOAD`] bytes.
pub fn read_event(stdin: &mut impl Read) -> Result<Value, HookError> {
    let mut raw = Vec::new(); // no-mut: read_to_end appends into it
    Read::take(stdin, MAX_PAYLOAD_U64 + 1)
        .read_to_end(&mut raw)
        .map_err(|_| HookError::Input("stdin is unreadable"))?;
    if raw.len() > MAX_PAYLOAD {
        return Err(HookError::Input("the payload is too large"));
    }
    let event: Value = serde_json::from_slice(&raw).map_err(|_| HookError::Input("the payload is not JSON"))?;
    if event.is_object() { Ok(event) } else { Err(HookError::Input("the payload is not an object")) }
}

/// Most bytes of a prompt sent to the daemon, the same limit the daemon keeps for a turn.
pub const PROMPT_MAX: usize = 65536;

/// The longest prefix of `text` of at most `max` bytes that ends on a character boundary.
fn bounded(text: &str, max: usize) -> &str {
    let end = (0..=max.min(text.len())).rev().find(|&i| text.is_char_boundary(i)).unwrap_or(0);
    text.get(..end).unwrap_or_default()
}

/// Most bytes of the `source` or `session_title` of a `SessionStart` sent to the daemon.
pub const TITLE_MAX: usize = 1024;

/// Most bytes of a reply sent to the daemon.
pub const REPLY_MAX: usize = 65536;

/// The fields the daemon uses. Only two carry text: the prompt of `UserPromptSubmit`, cut to [`PROMPT_MAX`] bytes,
/// and `last_assistant_message` of `Stop`, cut to [`REPLY_MAX`] bytes.
fn slim(event: &Value) -> Value {
    let name = event.get("hook_event_name").cloned().unwrap_or(Value::Null);
    let session = event.get("session_id").cloned().unwrap_or(Value::Null);
    let text = |key: &str| event.get(key).and_then(Value::as_str);
    if name.as_str() == Some("MessageDisplay") {
        let keep = |key: &str| event.get(key).cloned().unwrap_or(Value::Null);
        let delta = text("delta").map_or("", |d| bounded(d, REPLY_MAX));
        return json!({
            "hook_event_name": name, "session_id": session, "message_id": keep("message_id"),
            "index": keep("index"), "final": keep("final"), "agent_id": keep("agent_id"), "delta": delta
        });
    }
    match (name.as_str(), text("prompt"), text("last_assistant_message")) {
        (Some("SessionStart"), ..) => {
            let mut start = json!({"hook_event_name": name, "session_id": session}); // no-mut: fields are added when present
            for key in ["source", "session_title"] {
                if let (Some(value), Some(map)) = (text(key), start.as_object_mut()) {
                    map.insert(key.to_owned(), json!(bounded(value, TITLE_MAX)));
                }
            }
            start
        }
        (Some("UserPromptSubmit"), Some(text), _) => {
            json!({"hook_event_name": name, "session_id": session, "prompt": bounded(text, PROMPT_MAX)})
        }
        (Some("Stop"), _, Some(text)) => json!({
            "hook_event_name": name,
            "session_id": session,
            "last_assistant_message": bounded(text, REPLY_MAX)
        }),
        _ => json!({"hook_event_name": name, "session_id": session}),
    }
}

/// Sends one parsed event and returns the `output` of the daemon reply: the hook JSON to print, or `None`.
///
/// # Errors
///
/// Fails like [`send_event`].
pub fn send_event_output(
    socket: &Path,
    env: &HookEnv,
    event: &Value,
    timeout: Duration,
) -> Result<Option<Value>, HookError> {
    let params = json!({"task_id": env.task_id, "runtime_id": env.runtime_id, "event": slim(event)});
    let reply = call_value(socket.to_path_buf(), METHOD, params, timeout)?;
    Ok(reply.get("output").filter(|o| o.get("hookSpecificOutput").is_some()).cloned())
}

/// Sends the event on `stdin` to the daemon.
///
/// The socket is `env.socket`, else what `fallback` gives. `fallback` runs only when it is needed.
///
/// # Errors
///
/// Fails when the input is bad, no socket is known, or the daemon does not answer in `timeout`
/// or answers with an error.
pub fn forward(
    env: &HookEnv,
    fallback: impl FnOnce() -> Option<PathBuf>,
    stdin: &mut impl Read,
    timeout: Duration,
) -> Result<(), HookError> {
    let event = read_event(stdin)?;
    let socket = socket_for(env, fallback)?;
    send_event(&socket, env, &event, timeout)
}

/// The body of `lobstah hook`. Always succeeds and writes nothing.
pub fn run(env: &HookEnv, fallback: impl FnOnce() -> Option<PathBuf>, stdin: &mut impl Read) -> ExitCode {
    run_within(env, fallback, stdin, HOOK_TIMEOUT)
}

/// [`run`] with an explicit total wait.
pub fn run_within(
    env: &HookEnv,
    fallback: impl FnOnce() -> Option<PathBuf>,
    stdin: &mut impl Read,
    timeout: Duration,
) -> ExitCode {
    let _ = forward(env, fallback, stdin, timeout);
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testdir::TestDir;
    use lobstah_rpc::{self as rpc, ErrorCode, Response};
    use std::io::{BufReader, Write};
    use std::os::unix::net::UnixListener;
    use std::path::Path;
    use std::thread::JoinHandle;
    use std::time::Instant;

    const EVENT: &str = r#"{"hook_event_name":"Stop","session_id":"s1"}"#;

    fn env_for(socket: &Path) -> HookEnv {
        HookEnv { socket: Some(socket.to_path_buf()), task_id: "t1".to_owned(), runtime_id: "r1".to_owned(), exe: None }
    }

    fn no_fallback() -> Option<PathBuf> {
        None
    }

    fn serve_once(path: &Path, reply: Response, pause: Duration) -> JoinHandle<Vec<u8>> {
        let listener = UnixListener::bind(path).unwrap();
        std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let frame = rpc::read_frame(&mut BufReader::new(&stream)).unwrap();
            std::thread::sleep(pause);
            let _ = (&stream).write_all(&reply.encode());
            frame
        })
    }

    fn ok_reply() -> Response {
        Response::ok("1", json!({"output": {}}))
    }

    #[test]
    fn a_message_display_keeps_its_flush_fields_and_cuts_the_delta() {
        let long = "a".repeat(REPLY_MAX + 10);
        let ev = json!({"hook_event_name": "MessageDisplay", "session_id": "s1", "message_id": "m1", "index": 2,
            "final": true, "delta": long, "turn_id": "t", "cwd": "/x"});
        let sent = slim(&ev);
        assert_eq!((&sent["message_id"], &sent["index"], &sent["final"]), (&json!("m1"), &json!(2), &json!(true)));
        assert_eq!(sent["delta"].as_str().map(str::len), Some(REPLY_MAX));
        assert!(sent.get("cwd").is_none() && sent.get("turn_id").is_none());
    }

    #[test]
    fn the_environment_values_come_from_the_lookup_only() {
        let env = HookEnv::resolve(|n| Some(OsString::from(format!("/v-{n}"))));
        assert_eq!(env.socket, Some(PathBuf::from("/v-LOBSTAH_SOCKET")));
        assert_eq!((env.task_id.as_str(), env.runtime_id.as_str()), ("/v-LOBSTAH_TASK_ID", "/v-LOBSTAH_RUNTIME_ID"));
        assert_eq!(HookEnv::resolve(|_| None), HookEnv::default());
        assert_eq!(HookEnv::resolve(|_| Some(OsString::new())), HookEnv::default());
    }

    #[test]
    fn the_event_and_ids_reach_the_daemon_as_hook_event() {
        let dir = TestDir::new();
        let socket = dir.0.join("h.sock");
        let server = serve_once(&socket, ok_reply(), Duration::ZERO);
        forward(&env_for(&socket), no_fallback, &mut EVENT.as_bytes(), HOOK_TIMEOUT).unwrap();
        let request: Value = serde_json::from_slice(&server.join().unwrap()).unwrap();
        assert_eq!(request["method"], "hook.event");
        assert_eq!(request["params"]["task_id"], "t1");
        assert_eq!(request["params"]["runtime_id"], "r1");
        assert_eq!(request["params"]["event"], serde_json::from_str::<Value>(EVENT).unwrap());
    }

    #[test]
    fn a_session_start_carries_its_source_and_title_only() {
        let event = json!({"hook_event_name": "SessionStart", "session_id": "s", "source": "resume", "session_title": "T", "cwd": "/x"});
        assert_eq!(
            slim(&event),
            json!({"hook_event_name": "SessionStart", "session_id": "s", "source": "resume", "session_title": "T"})
        );
        let bare = json!({"hook_event_name": "SessionStart", "session_id": "s"});
        assert_eq!(slim(&bare), bare);
    }

    #[test]
    fn only_a_prompt_event_carries_text_and_it_is_bounded() {
        let long = "é".repeat(PROMPT_MAX);
        let prompt = json!({"hook_event_name": "UserPromptSubmit", "session_id": "s1", "prompt": long, "x": 1});
        let sent = slim(&prompt);
        assert_eq!(sent.as_object().map(serde_json::Map::len), Some(3));
        let text = sent["prompt"].as_str().unwrap();
        assert!(text.len() <= PROMPT_MAX && text.chars().all(|c| c == 'é') && text.len() > PROMPT_MAX - 2);
        let stop = json!({"hook_event_name": "Stop", "session_id": "s1", "prompt": "secret", "other": "x"});
        assert_eq!(slim(&stop), json!({"hook_event_name": "Stop", "session_id": "s1"}));
        let start = json!({"hook_event_name": "SessionStart", "session_id": "s1", "last_assistant_message": "m"});
        assert_eq!(slim(&start), json!({"hook_event_name": "SessionStart", "session_id": "s1"}));
    }

    #[test]
    fn a_stop_carries_its_reply_cut_on_a_character_boundary() {
        let long = format!("a{}", "é".repeat(REPLY_MAX));
        let stop = json!({"hook_event_name": "Stop", "session_id": "s1", "last_assistant_message": long, "x": 1});
        let sent = slim(&stop);
        assert_eq!(sent.as_object().map(serde_json::Map::len), Some(3));
        let text = sent["last_assistant_message"].as_str().unwrap();
        assert_eq!(text.len(), REPLY_MAX - 1);
        assert!(text.starts_with('a') && text.chars().skip(1).all(|c| c == 'é'));
        let short = json!({"hook_event_name": "Stop", "session_id": "s1", "last_assistant_message": "! ls"});
        assert_eq!(slim(&short)["last_assistant_message"], "! ls");
    }

    #[test]
    fn a_missing_daemon_is_an_error_and_the_command_still_succeeds() {
        let dir = TestDir::new();
        let env = env_for(&dir.0.join("none.sock"));
        assert!(matches!(forward(&env, no_fallback, &mut EVENT.as_bytes(), HOOK_TIMEOUT), Err(HookError::Call(_))));
        assert_eq!(run(&env, no_fallback, &mut EVENT.as_bytes()), ExitCode::SUCCESS);
    }

    #[test]
    fn an_error_reply_is_an_error_and_the_command_still_succeeds() {
        let dir = TestDir::new();
        let socket = dir.0.join("h.sock");
        let reply = Response::fail("1", ErrorCode::TaskNotFound, "no task");
        let server = serve_once(&socket, reply, Duration::ZERO);
        let got = forward(&env_for(&socket), no_fallback, &mut EVENT.as_bytes(), HOOK_TIMEOUT);
        assert!(matches!(got, Err(HookError::Call(CallError::Remote(_)))), "{got:?}");
        server.join().unwrap();
        assert_eq!(run(&env_for(&socket), no_fallback, &mut EVENT.as_bytes()), ExitCode::SUCCESS);
    }

    #[test]
    fn bad_input_never_reaches_the_daemon_and_the_command_succeeds() {
        let dir = TestDir::new();
        let env = env_for(&dir.0.join("none.sock"));
        let big = format!("{{\"a\":\"{}\"}}", "x".repeat(MAX_PAYLOAD));
        for input in ["", "not json", "[1,2]", "42", big.as_str()] {
            let got = forward(&env, no_fallback, &mut input.as_bytes(), HOOK_TIMEOUT);
            assert!(matches!(got, Err(HookError::Input(_))), "{:?}", input.get(..12));
            assert_eq!(run(&env, no_fallback, &mut input.as_bytes()), ExitCode::SUCCESS);
        }
    }

    #[test]
    fn a_payload_of_exactly_the_cap_is_read() {
        let body = format!("{{\"a\":\"{}\"}}", "x".repeat(MAX_PAYLOAD - 8));
        assert_eq!(body.len(), MAX_PAYLOAD);
        assert!(read_event(&mut body.as_bytes()).is_ok());
        assert!(read_event(&mut format!("{body} ").as_bytes()).is_err());
    }

    #[test]
    fn the_fallback_socket_is_used_only_without_an_environment_socket() {
        let dir = TestDir::new();
        let socket = dir.0.join("f.sock");
        let server = serve_once(&socket, ok_reply(), Duration::ZERO);
        let env = HookEnv { socket: None, ..env_for(&socket) };
        forward(&env, || Some(socket.clone()), &mut EVENT.as_bytes(), HOOK_TIMEOUT).unwrap();
        server.join().unwrap();
        let none = forward(&env, no_fallback, &mut EVENT.as_bytes(), HOOK_TIMEOUT);
        assert!(matches!(none, Err(HookError::NoSocket)));
        let own = env_for(&dir.0.join("none.sock"));
        let never = || -> Option<PathBuf> { Some(PathBuf::from("/nonexistent/fallback-ran")) };
        let got = forward(&own, never, &mut EVENT.as_bytes(), HOOK_TIMEOUT);
        assert!(
            matches!(&got, Err(HookError::Call(CallError::Connect { path, .. })) if path.ends_with("none.sock")),
            "{got:?}"
        );
    }

    #[test]
    fn a_silent_daemon_ends_at_the_timeout() {
        let dir = TestDir::new();
        let socket = dir.0.join("slow.sock");
        let server = serve_once(&socket, ok_reply(), Duration::from_millis(1500));
        let started = Instant::now();
        let got = forward(&env_for(&socket), no_fallback, &mut EVENT.as_bytes(), Duration::from_millis(150));
        assert!(matches!(got, Err(HookError::Call(_))), "{got:?}");
        assert!(started.elapsed() < Duration::from_millis(1200));
        server.join().unwrap();
    }

    #[test]
    fn a_daemon_that_accepts_and_never_answers_ends_at_the_timeout_and_the_command_succeeds() {
        let dir = TestDir::new();
        let socket = dir.0.join("mute.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        let (release, held) = std::sync::mpsc::channel::<()>();
        let server = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let _ = held.recv();
            drop(stream);
        });
        let started = Instant::now();
        let timeout = Duration::from_millis(200);
        let got = forward(&env_for(&socket), no_fallback, &mut EVENT.as_bytes(), timeout);
        assert!(matches!(got, Err(HookError::Call(_))), "{got:?}");
        assert!(started.elapsed() < timeout + Duration::from_millis(400), "{:?}", started.elapsed());
        assert_eq!(run_within(&env_for(&socket), no_fallback, &mut EVENT.as_bytes(), timeout), ExitCode::SUCCESS);
        release.send(()).unwrap();
        server.join().unwrap();
    }

    #[test]
    fn a_socket_value_that_is_not_an_absolute_path_is_refused_and_the_command_succeeds() {
        let env = HookEnv::resolve(|n| (n == "LOBSTAH_SOCKET").then(|| OsString::from("rel/h.sock")));
        let never = || -> Option<PathBuf> { Some(PathBuf::from("/nonexistent/fallback-ran")) };
        let got = forward(&env, never, &mut EVENT.as_bytes(), Duration::from_millis(100));
        assert!(matches!(got, Err(HookError::BadSocket)), "{got:?}");
        assert_eq!(run(&env, never, &mut EVENT.as_bytes()), ExitCode::SUCCESS);
    }

    #[test]
    fn the_timeout_is_a_small_fixed_value() {
        assert!(HOOK_TIMEOUT <= Duration::from_secs(10));
    }
}
