use std::io;

use lobstah::hooks::HookEnv;
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args_os().skip(1).map(|a| a.to_string_lossy().into_owned()).collect();
    // The one place the hook command reads its environment. Tests pass their own values.
    let hook_env = HookEnv::resolve(|name| std::env::var_os(name));
    lobstah::cli::run(&args, &hook_env, &mut io::stdin().lock(), &mut io::stdout().lock(), &mut io::stderr().lock())
}
