//! The Claude flags that Lobstah owns. A user cannot pass them.

/// Pairs a flag with the one-line reason the daemon gives when it refuses the flag.
macro_rules! owned {
    ($($flag:literal $(=> $why:literal)?),* $(,)?) => {
        &[$(($flag, owned!(@why $flag $(, $why)?))),*]
    };
    (@why $flag:literal) => {
        concat!("`", $flag, "` belongs to Lobstah and cannot be passed")
    };
    (@why $flag:literal, $why:literal) => {
        concat!("`", $flag, "` ", $why)
    };
}

/// What to do instead of a worktree flag. The CLI shows it after its refusal.
pub const WORKTREE_ADVICE: &str = "Make the worktree first and pass it with `lobstah new --cwd <dir>`";

/// Flags that set the session id, resume or fork a session, change hooks or settings, or make the session
/// non-interactive or non-local, or move Claude to another directory or tmux session.
const OWNED: &[(&str, &str)] = owned![
    "--session-id",
    "--resume",
    "-r",
    "--continue",
    "-c",
    "--fork-session",
    "--settings",
    "-p",
    "--print",
    "--bare",
    "--safe-mode",
    "--no-session-persistence",
    "--from-pr",
    "--teleport",
    "--bg",
    "--background",
    "--cloud",
    "--environment",
    "--desktop",
    "--output-format",
    "--input-format",
    "-w" => "makes a new worktree, so every resume would start Claude in another directory",
    "--worktree" => "makes a new worktree, so every resume would start Claude in another directory",
    "--tmux" => "moves Claude into a tmux session that Lobstah does not own",
];

/// Short flags that take a value, with or without a space. The rest of the cluster is that value.
const SHORT_WITH_VALUE: [char; 3] = ['n', 'd', 'w'];

/// The reason for an argument that names a flag Lobstah owns, or `None`.
///
/// A flag may carry its value after `=` or after a space in one argument. A cluster of short flags
/// (`-pc`) or a short flag with an attached value (`-rabc`) counts too.
#[must_use]
pub fn owned_reason(arg: &str) -> Option<&'static str> {
    let name = flag_name(arg);
    if let Some((_, why)) = OWNED.iter().find(|(flag, _)| *flag == name) {
        return Some(why);
    }
    let cluster = name.strip_prefix('-').filter(|rest| !rest.starts_with('-'))?;
    for c in cluster.chars() {
        if let Some((_, why)) = OWNED.iter().find(|(flag, _)| flag.len() == 2 && flag.ends_with(c)) {
            return Some(why);
        }
        if SHORT_WITH_VALUE.contains(&c) {
            break;
        }
    }
    None
}

/// What to do instead of an owned argument, or `None` when no advice applies.
#[must_use]
pub fn owned_advice(arg: &str) -> Option<&'static str> {
    let name = owned_reason(arg).and_then(|why| why.split('`').nth(1))?;
    matches!(name, "-w" | "--worktree").then_some(WORKTREE_ADVICE)
}

/// The first argument that names a flag Lobstah owns, or `None`.
#[must_use]
pub fn owned_flag(args: &[String]) -> Option<&str> {
    args.iter().map(String::as_str).find(|a| owned_reason(a).is_some())
}

/// The flag name of an owned argument, such as `--resume` for `--resume=abc`.
#[must_use]
pub fn flag_name(arg: &str) -> &str {
    arg.split(['=', ' ']).next().unwrap_or_default()
}

/// Claude Code version whose `claude --help` the three flag lists below come from.
pub const HELP_VERSION: &str = "2.1.337";

/// Flags that take one value (`<x>`, or an optional `[x]`) in that help, long and short forms.
const VALUE_FLAGS: &[&str] = &[
    "--agent",
    "--agents",
    "--append-system-prompt",
    "--autocompact",
    "--cloud",
    "-d",
    "--debug",
    "--debug-file",
    "--effort",
    "--environment",
    "--fallback-model",
    "--from-pr",
    "--input-format",
    "--json-schema",
    "--max-budget-usd",
    "--model",
    "-n",
    "--name",
    "--output-format",
    "--permission-mode",
    "--permission-prompts",
    "--plugin-dir",
    "--plugin-url",
    "--prompt-suggestions",
    "--remote-control",
    "--remote-control-session-name-prefix",
    "-r",
    "--resume",
    "--session-id",
    "--setting-sources",
    "--settings",
    "--system-prompt",
    "--system-prompt-snapshot",
    "--teleport",
    "-w",
    "--worktree",
];

/// Flags that take many values (`<x...>`). Claude reads every following non-dash argument as a value, so a prompt must follow `--`.
const VARIADIC_FLAGS: &[&str] = &[
    "--add-dir",
    "--allowedTools",
    "--allowed-tools",
    "--betas",
    "--disallowedTools",
    "--disallowed-tools",
    "--file",
    "--mcp-config",
    "--tools",
];

/// Flags with no value in that help.
const BOOLEAN_FLAGS: &[&str] = &[
    "--allow-dangerously-skip-permissions",
    "--ax-screen-reader",
    "--bg",
    "--background",
    "--bare",
    "--brief",
    "--chrome",
    "-c",
    "--continue",
    "--dangerously-skip-permissions",
    "--desktop",
    "--disable-slash-commands",
    "--exclude-dynamic-system-prompt-sections",
    "--fork-session",
    "--forward-subagent-text",
    "-h",
    "--help",
    "--ide",
    "--include-hook-events",
    "--include-partial-messages",
    "--no-chrome",
    "--no-session-persistence",
    "-p",
    "--print",
    "--replay-user-messages",
    "--restricted",
    "--safe-mode",
    "--strict-mcp-config",
    "--tmux",
    "--verbose",
    "-v",
    "--version",
];

/// Splits the Claude arguments given at creation into `(options, positional)`. Claude's form is `claude [options] [prompt]`.
///
/// Options are reused on resume. Positional arguments (the prompt) are used by the first launch only.
/// - An argument that starts with `-` is an option. `--flag=value` is one option.
/// - The argument after a value flag is its value. A variadic flag takes every following non-dash argument.
/// - `--` ends the options. Everything after it is positional, and the `--` itself is dropped.
/// - A flag in no list that is followed by a non-dash argument takes it as its value, because dropping a real
///   value would break the resume. A prompt in that shape is sent again. This is a known limit.
#[must_use]
pub fn split_prompt(args: &[String]) -> (Vec<String>, Vec<String>) {
    let (mut options, mut positional) = (Vec::new(), Vec::new()); // no-mut: both grow
    let (mut value_next, mut variadic) = (false, false); // no-mut: the state follows each argument
    for (at, arg) in args.iter().enumerate() {
        if arg == "--" {
            positional.extend(args.iter().skip(at + 1).cloned());
            break;
        }
        if arg.starts_with('-') && arg != "-" {
            let name = arg.as_str();
            variadic = VARIADIC_FLAGS.contains(&name);
            value_next = !variadic
                && !arg.contains('=')
                && !BOOLEAN_FLAGS.contains(&name)
                && (VALUE_FLAGS.contains(&name) || !is_known_short_cluster(name));
            options.push(arg.clone());
        } else if variadic || value_next {
            value_next = false;
            options.push(arg.clone());
        } else {
            positional.push(arg.clone());
        }
    }
    (options, positional)
}

/// True for a short flag with an attached value or a cluster (`-nfoo`, `-pc`), which has no separate value.
fn is_known_short_cluster(name: &str) -> bool {
    name.len() > 2 && !name.starts_with("--")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(args: &[&str]) -> Option<String> {
        let owned: Vec<String> = args.iter().map(|a| (*a).to_owned()).collect();
        owned_flag(&owned).map(str::to_owned)
    }

    #[test]
    fn every_owned_flag_is_found_alone_with_equals_and_with_a_space() {
        for &(flag, _) in OWNED {
            assert_eq!(found(&[flag]).as_deref(), Some(flag));
            assert_eq!(found(&["--model", "x", &format!("{flag}=v")]).as_deref(), Some(format!("{flag}=v").as_str()));
            assert_eq!(found(&[&format!("{flag} v")]).as_deref(), Some(format!("{flag} v").as_str()));
        }
    }

    #[test]
    fn supported_and_unknown_flags_pass() {
        assert_eq!(found(&[]), None);
        assert_eq!(found(&["--model", "opus", "--effort=low", "--add-dir", "/x", "--agent", "lead"]), None);
        assert_eq!(found(&["--permission-mode", "plan", "--print-me", "-x", "-xv", "--resumed", "--bare-x"]), None);
        assert_eq!(found(&["-n", "wname", "-nw", "--worktree-x", "--tmuxx"]), None);
    }

    #[test]
    fn worktree_and_tmux_flags_are_refused_in_every_form() {
        for arg in ["-w", "-wname", "-xw", "--worktree", "--worktree=x", "--tmux", "--tmux=classic"] {
            assert_eq!(found(&[arg]).as_deref(), Some(arg), "{arg}");
        }
        assert!(owned_reason("-wname").is_some_and(|why| why.starts_with("`-w` makes a new worktree")));
        assert_eq!(owned_advice("--worktree=x"), Some(WORKTREE_ADVICE));
        assert_eq!(owned_advice("-xw"), Some(WORKTREE_ADVICE));
        assert_eq!(owned_advice("--tmux"), None);
        assert_eq!(owned_advice("-p"), None);
    }

    #[test]
    fn short_flag_clusters_and_attached_values_are_refused() {
        for arg in ["-pc", "-cp", "-rabc", "-cx", "-xp", "-r=abc"] {
            assert_eq!(found(&[arg]).as_deref(), Some(arg), "{arg}");
        }
        for arg in ["-x", "-xv", "-nrp", "-dc", "--print-me", "--cx", "-"] {
            assert_eq!(found(&[arg]), None, "{arg}");
        }
    }

    #[test]
    fn the_reason_names_the_flag() {
        assert_eq!(owned_reason("--resume=abc"), Some("`--resume` belongs to Lobstah and cannot be passed"));
        assert_eq!(owned_reason("-pc"), Some("`-p` belongs to Lobstah and cannot be passed"));
        assert_eq!(owned_reason("--model"), None);
    }

    #[test]
    fn a_value_that_is_an_owned_flag_is_refused() {
        assert_eq!(found(&["--model", "-p"]).as_deref(), Some("-p"));
    }

    #[test]
    fn the_flag_name_stops_at_equals_or_space() {
        assert_eq!(flag_name("--resume=abc"), "--resume");
        assert_eq!(flag_name("-r abc"), "-r");
        assert_eq!(flag_name("--print"), "--print");
    }

    fn split(args: &[&str]) -> (Vec<String>, Vec<String>) {
        let owned: Vec<String> = args.iter().map(|a| (*a).to_owned()).collect();
        split_prompt(&owned)
    }

    fn strs(v: &[&str]) -> Vec<String> {
        v.iter().map(|a| (*a).to_owned()).collect()
    }

    #[test]
    fn the_split_keeps_options_and_drops_only_the_prompt() {
        let none: &[&str] = &[];
        let cases: &[(&[&str], &[&str], &[&str])] = &[
            (&[], none, none),
            (&["do X"], none, &["do X"]),
            (&["--model", "opus", "do X"], &["--model", "opus"], &["do X"]),
            (&["--model=opus", "do X"], &["--model=opus"], &["do X"]),
            (&["--verbose", "do X"], &["--verbose"], &["do X"]),
            (&["--verbose", "--chrome"], &["--verbose", "--chrome"], none),
            (&["-n", "nm", "do X"], &["-n", "nm"], &["do X"]),
            (&["-nnm", "do X"], &["-nnm"], &["do X"]),
            (&["--add-dir", "/a", "/b", "do X"], &["--add-dir", "/a", "/b", "do X"], none),
            (&["--add-dir", "/a", "--", "do X"], &["--add-dir", "/a"], &["do X"]),
            (&["--", "--weird prompt"], none, &["--weird prompt"]),
            (&["--model", "opus", "--", "-x", "y"], &["--model", "opus"], &["-x", "y"]),
            (&["42"], none, &["42"]),
            (&["/tmp/some/path"], none, &["/tmp/some/path"]),
            (&["--effort", "42", "/p"], &["--effort", "42"], &["/p"]),
            (&["--unknown", "val"], &["--unknown", "val"], none),
            (&["--unknown=1", "do X"], &["--unknown=1"], &["do X"]),
            (&["a", "b"], none, &["a", "b"]),
        ];
        for (input, options, positional) in cases {
            assert_eq!(split(input), (strs(options), strs(positional)), "{input:?}");
        }
    }

    #[test]
    fn every_listed_value_flag_takes_the_next_argument() {
        for flag in VALUE_FLAGS {
            assert_eq!(split(&[flag, "v", "do X"]), (strs(&[flag, "v"]), strs(&["do X"])), "{flag}");
        }
        for flag in BOOLEAN_FLAGS {
            assert_eq!(split(&[flag, "do X"]), (strs(&[flag]), strs(&["do X"])), "{flag}");
        }
    }
}
