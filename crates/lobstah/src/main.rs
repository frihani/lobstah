use std::io;
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args_os().skip(1).map(|a| a.to_string_lossy().into_owned()).collect();
    lobstah::cli::run(&args, &mut io::stdout().lock(), &mut io::stderr().lock())
}
