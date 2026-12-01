//! Command line surface. Holds no state. Only `--help` and `--version` exist so far.

use std::io::Write;
use std::process::ExitCode;

use crate::output;

const USAGE: &str = "\
lobstah: local task and session manager for Claude Code

Early development. No task commands exist yet.

Usage:
  lobstah [OPTIONS]

Options:
  -h, --help       Print this help
  -V, --version    Print the version";

/// Runs the CLI with `args` (without the program name) and returns the exit code.
///
/// Normal output goes to `out`. Errors go to `err`.
pub fn run(args: &[String], out: &mut impl Write, err: &mut impl Write) -> ExitCode {
    let (code, sent) = match args.first().map(String::as_str) {
        Some("-V" | "--version") => (ExitCode::SUCCESS, output::line(out, &version_line())),
        Some("-h" | "--help") => (ExitCode::SUCCESS, output::line(out, USAGE)),
        Some(other) => (ExitCode::from(2), usage_error(err, &format!("unknown argument: {other}"))),
        None => (ExitCode::from(2), usage_error(err, "no command given")),
    };
    if sent.is_err() { ExitCode::FAILURE } else { code }
}

fn version_line() -> String {
    format!("lobstah {}", env!("CARGO_PKG_VERSION"))
}

fn usage_error(err: &mut impl Write, message: &str) -> std::io::Result<()> {
    output::line(err, &format!("lobstah: {message}"))?;
    output::line(err, USAGE)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::output::sink::Sink;

    fn run_with(args: &[&str]) -> (ExitCode, String, String) {
        let owned: Vec<String> = args.iter().map(|a| (*a).to_owned()).collect();
        let (out, err) = (Sink::default(), Sink::default());
        let code = run(&owned, &mut &out, &mut &err);
        (code, out.text(), err.text())
    }

    #[test]
    fn version_flag_prints_version() {
        for flag in ["--version", "-V"] {
            let (code, out, err) = run_with(&[flag]);
            assert_eq!(code, ExitCode::SUCCESS);
            assert_eq!(out, format!("lobstah {}\n", env!("CARGO_PKG_VERSION")));
            assert!(err.is_empty());
        }
    }

    #[test]
    fn help_flag_prints_usage() {
        for flag in ["--help", "-h"] {
            let (code, out, _) = run_with(&[flag]);
            assert_eq!(code, ExitCode::SUCCESS);
            assert!(out.contains("Usage:"));
        }
    }

    #[test]
    fn unknown_argument_fails_with_usage_on_stderr() {
        let (code, out, err) = run_with(&["bogus"]);
        assert_eq!(code, ExitCode::from(2));
        assert!(out.is_empty());
        assert!(err.contains("unknown argument: bogus"));
        assert!(err.contains("Usage:"));
    }

    #[test]
    fn no_argument_fails() {
        let (code, _, err) = run_with(&[]);
        assert_eq!(code, ExitCode::from(2));
        assert!(err.contains("no command given"));
    }
}
