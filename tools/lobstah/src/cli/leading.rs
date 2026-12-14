//! The rewrite of a leading flag before clap parses the arguments (PARITY C6.3).

/// `-v` becomes `--version`. Any other first argument that starts with `-`, except the help and version flags, runs `new`.
pub(super) fn rewrite(args: &[String]) -> Vec<String> {
    match args.split_first() {
        Some((first, rest)) if first == "-v" => {
            std::iter::once("--version".to_owned()).chain(rest.iter().cloned()).collect()
        }
        Some((first, _)) if first.starts_with('-') && !is_builtin(first) => {
            std::iter::once("new".to_owned()).chain(args.iter().cloned()).collect()
        }
        _ => args.to_vec(),
    }
}

fn is_builtin(flag: &str) -> bool {
    matches!(flag, "-h" | "--help" | "-V" | "--version")
}

#[cfg(test)]
mod tests {
    use super::rewrite;

    fn words(args: &[&str]) -> Vec<String> {
        args.iter().map(|a| (*a).to_owned()).collect()
    }

    #[test]
    fn a_leading_flag_runs_new_with_all_the_arguments() {
        assert_eq!(rewrite(&words(&["--model", "x"])), words(&["new", "--model", "x"]));
        assert_eq!(rewrite(&words(&["--", "--model", "x"])), words(&["new", "--", "--model", "x"]));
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
