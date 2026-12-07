//! The daemon socket and the calls the hook makes on it.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use lobstah_rpc::{self as rpc, CallError};
use serde_json::{Value, json};

use super::{HookEnv, HookError, METHOD, slim};

/// The daemon socket: `env.socket`, else what `fallback` gives.
///
/// # Errors
///
/// Fails when the path in the environment is not absolute or no socket is known.
pub fn socket_for(env: &HookEnv, fallback: impl FnOnce() -> Option<PathBuf>) -> Result<PathBuf, HookError> {
    if env.socket.as_ref().is_some_and(|s| !s.is_absolute()) {
        return Err(HookError::BadSocket);
    }
    env.socket.clone().or_else(fallback).ok_or(HookError::NoSocket)
}

/// Sends one parsed event to the daemon as a `hook.event` call.
///
/// # Errors
///
/// Fails when the daemon does not answer in `timeout` or answers with an error.
pub fn send_event(socket: &Path, env: &HookEnv, event: &Value, timeout: Duration) -> Result<(), HookError> {
    let params = json!({"task_id": env.task_id, "runtime_id": env.runtime_id, "event": slim(event)});
    call_value(socket.to_path_buf(), METHOD, params, timeout).map(|_| ())
}

/// Like [`call_value`], and drops the result.
///
/// # Errors
///
/// Fails like [`call_value`].
pub(crate) fn call_within(
    socket: PathBuf,
    method: &'static str,
    params: Value,
    timeout: Duration,
) -> Result<(), HookError> {
    call_value(socket, method, params, timeout).map(|_| ())
}

/// Runs the call on a helper thread and stops waiting after `timeout`, whatever the daemon does.
///
/// # Errors
///
/// Fails when the daemon does not answer in `timeout` or answers with an error.
pub fn call_value(socket: PathBuf, method: &'static str, params: Value, timeout: Duration) -> Result<Value, HookError> {
    let late =
        || HookError::Call(CallError::Io(io::Error::new(io::ErrorKind::TimedOut, "the daemon did not answer in time")));
    let (tx, rx) = mpsc::channel();
    thread::Builder::new()
        .spawn(move || {
            let _ = tx.send(rpc::call_timeout(&socket, method, &params, timeout));
        })
        .map_err(|e| HookError::Call(CallError::Io(e)))?;
    match rx.recv_timeout(timeout) {
        Ok(answer) => answer.map_err(HookError::Call),
        Err(_) => Err(late()),
    }
}
