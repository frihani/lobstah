use std::io;

use lobstah_claude::hooks::HookEnv;
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args_os().skip(1).map(|a| a.to_string_lossy().into_owned()).collect();
    // The one place the hook command and the wrapper read their environment and their own path. Tests pass their own values.
    let exe = std::env::current_exe().and_then(std::fs::canonicalize).ok();
    let hook_env = HookEnv { exe, ..HookEnv::resolve(|name| std::env::var_os(name)) };
    let term = lobstah::new_task::Terminal::detect();
    lobstah::cli::run_in(
        &args,
        &hook_env,
        term,
        &mut io::stdin().lock(),
        &mut io::stdout().lock(),
        &mut io::stderr().lock(),
    )
}
