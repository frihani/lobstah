//! The rewrite of a leading flag before clap parses the arguments (PARITY C6.3).

/// `-v` becomes `--version`. Any other first argument that starts with `-`, except the help and version flags, runs `new`.
pub(super) fn rewrite(args: &[String]) -> Vec<String> {
    match args.split_first() {
        Some((first, rest)) if first == "-v" => {
            std::iter::once("--version".to_owned()).chain(rest.iter().cloned()).collect()
        }
        Some((first, _)) if first.starts_with('-') && !is_builtin(first) => {
            std::iter::once("new".to_owned()).chain(split_new_args(args)).collect()
        }
        // `new fix the bug` gives Claude the words as its first prompt, as the Go build did.
        Some((first, rest)) if first == "new" => std::iter::once(first.clone()).chain(split_new_args(rest)).collect(),
        _ => args.to_vec(),
    }
}

fn is_builtin(flag: &str) -> bool {
    matches!(flag, "-h" | "--help" | "-V" | "--version")
}

/// Keeps the leading flags that `new` owns. From the first other argument on, everything goes after `--` for Claude.
fn split_new_args(args: &[String]) -> Vec<String> {
    let mut out = Vec::new(); // no-mut: built up one argument at a time
    // no-mut: the iterator advances as the arguments are read
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        match arg.as_str() {
            "--" => {
                out.push(arg.clone());
                out.extend(rest.by_ref().cloned());
                return out;
            }
            "--no-attach" | "--json" | "-h" | "--help" => out.push(arg.clone()),
            "--cwd" | "--resume" => {
                out.push(arg.clone());
                out.extend(rest.next().cloned());
            }
            other if other.starts_with("--cwd=") || other.starts_with("--resume=") => out.push(arg.clone()),
            _ => {
                out.push("--".to_owned());
                out.push(arg.clone());
                out.extend(rest.by_ref().cloned());
                return out;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::rewrite;
    use crate::cli::Cli;
    use clap::Parser;

    fn words(args: &[&str]) -> Vec<String> {
        args.iter().map(|a| (*a).to_owned()).collect()
    }

    #[test]
    fn a_leading_flag_runs_new_and_sends_claudes_arguments_after_the_separator() {
        let table: [(&[&str], &[&str]); 8] = [
            (&["--model", "opus"], &["new", "--", "--model", "opus"]),
            (&["--no-attach", "--model", "opus"], &["new", "--no-attach", "--", "--model", "opus"]),
            (&["--resume", "u-1"], &["new", "--resume", "u-1"]),
            (&["--resume=u-1", "--json"], &["new", "--resume=u-1", "--json"]),
            (&["--model", "opus", "--", "extra"], &["new", "--", "--model", "opus", "--", "extra"]),
            (&["--"], &["new", "--"]),
            (&["-"], &["new", "--", "-"]),
            (&["--json"], &["new", "--json"]),
        ];
        for (input, want) in table {
            assert_eq!(rewrite(&words(input)), words(want), "{input:?}");
        }
        assert_eq!(rewrite(&words(&["--", "--model", "x"])), words(&["new", "--", "--model", "x"]));
    }

    #[test]
    fn every_rewritten_form_parses_and_a_leading_flag_wants_the_daemon() {
        for input in [
            &["--model", "opus"][..],
            &["--no-attach", "--model", "opus"],
            &["--resume", "u-1"],
            &["--cwd", "/x", "-c"],
        ] {
            let out = rewrite(&words(input));
            let argv = std::iter::once("lobstah".to_owned()).chain(out.iter().cloned());
            assert!(Cli::try_parse_from(argv).is_ok(), "{input:?} -> {out:?}");
            assert!(crate::daemon_start::wants_daemon(&out, false), "{out:?}");
        }
    }

    #[test]
    fn words_after_new_go_to_claude_as_the_prompt() {
        let table: [(&[&str], &[&str]); 6] = [
            (&["new", "fix the bug"], &["new", "--", "fix the bug"]),
            (&["new", "--no-attach", "fix", "it"], &["new", "--no-attach", "--", "fix", "it"]),
            (&["new", "--model", "opus", "go"], &["new", "--", "--model", "opus", "go"]),
            (&["new", "--", "go"], &["new", "--", "go"]),
            (&["new", "--help"], &["new", "--help"]),
            (&["new"], &["new"]),
        ];
        for (input, want) in table {
            let out = rewrite(&words(input));
            assert_eq!(out, words(want), "{input:?}");
            if !input.contains(&"--help") {
                let argv = std::iter::once("lobstah".to_owned()).chain(out);
                assert!(Cli::try_parse_from(argv).is_ok(), "{input:?}");
            }
        }
    }

    #[test]
    fn help_and_version_flags_are_left_to_clap() {
        for flag in ["-h", "--help", "-V", "--version"] {
            assert_eq!(rewrite(&words(&[flag])), words(&[flag]));
        }
    }

    #[test]
    fn a_short_v_becomes_the_version_flag() {
        assert_eq!(rewrite(&words(&["-v"])), words(&["--version"]));
    }

    #[test]
    fn commands_and_no_arguments_are_unchanged() {
        assert_eq!(rewrite(&words(&["list", "--all"])), words(&["list", "--all"]));
        assert_eq!(rewrite(&words(&["nope"])), words(&["nope"]));
        assert!(rewrite(&[]).is_empty());
    }
}
