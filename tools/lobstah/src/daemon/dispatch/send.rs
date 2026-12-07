//! `task.send`: routes a text into a task (SPEC 22, 23). The spec names no RPC for it, so the name,
//! and the params `task`, `text` and `source`, are this build's own. No text is logged or put in an error.

use super::*;
use lobstah_core::input::Route;
use lobstah_tasks::Sent;

#[derive(Deserialize)]
struct SendParams {
    task: String,
    text: String,
    #[serde(default = "desktop")]
    source: String,
}

fn desktop() -> String {
    "desktop".to_owned()
}

/// The error of a route this build refuses. The message names the route.
fn refusal(route: Route) -> (ErrorCode, String) {
    let code = match route {
        Route::NeedsReopen => ErrorCode::TaskDone,
        Route::NeedsRecovery => ErrorCode::RecoveryRequired,
        _ => ErrorCode::InvalidRequest,
    };
    (code, format!("route {}: not built in this version, nothing was stored", route.as_str()))
}

pub(super) fn send_response(tasks: &Tasks, id: &str, params: &Value) -> Response {
    let p = match serde_json::from_value::<SendParams>(params.clone()) {
        Ok(p) => p,
        Err(_) => return Response::fail(id, ErrorCode::InvalidRequest, "invalid params: task and text are required"),
    };
    match tasks.send_input(&p.task, &p.text, &p.source) {
        Err(e) => Response::fail(id, code_for(&e), &e.to_string()),
        Ok(Sent::Injected) => Response::ok(id, json!({"result": "injected"})),
        Ok(Sent::Queued { pending }) => Response::ok(id, json!({"result": "queued", "pending": pending})),
        Ok(Sent::QueuedWithError { pending }) => {
            Response::ok(id, json!({"result": "queued", "pending": pending, "route": Route::QueueWithError.as_str()}))
        }
        Ok(Sent::PasteFailed { pending }) => {
            let why = format!("the paste failed. The input stays queued ({pending} pending)");
            Response::fail(id, ErrorCode::Internal, &why)
        }
        Ok(Sent::Lost) => Response::fail(id, ErrorCode::Internal, "the paste failed and the input was lost"),
        Ok(Sent::Refused(route)) => {
            let (code, why) = refusal(route);
            Response::fail(id, code, &why)
        }
    }
}
