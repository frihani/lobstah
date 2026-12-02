//! A new error type must implement `Error`, or this file stops compiling once it is listed here.

use std::error::Error;

fn is_error<E: Error>() {}

#[test]
fn every_error_type_implements_error() {
    is_error::<lobstah_domain::ids::IdError>();
    is_error::<lobstah_domain::task::IllegalTransition>();
    is_error::<lobstah_app::AppError>();
    is_error::<lobstah_adapters::sqlite::StoreError>();
    is_error::<lobstah::paths::PathError>();
    is_error::<lobstah::rpc::FrameError>();
    is_error::<lobstah::rpc::CallError>();
    is_error::<lobstah::hooks::HookError>();
    is_error::<lobstah::daemon::DaemonError>();
}
