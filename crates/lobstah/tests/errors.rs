//! A new error type must implement `Error`, or this file stops compiling once it is listed here.

use std::error::Error;

fn is_error<E: Error>() {}

#[test]
fn every_error_type_implements_error() {
    is_error::<lobstah_core::ids::IdError>();
    is_error::<lobstah_core::task::IllegalTransition>();
    is_error::<lobstah_tasks::AppError>();
    is_error::<lobstah_database::StoreError>();
    is_error::<lobstah::paths::PathError>();
    is_error::<lobstah_rpc::FrameError>();
    is_error::<lobstah_rpc::CallError>();
    is_error::<lobstah_claude::hooks::HookError>();
    is_error::<lobstah::daemon::DaemonError>();
}
