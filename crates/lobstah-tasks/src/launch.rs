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
}
