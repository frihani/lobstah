use super::*;
use crate::output::sink::Sink;
use crate::testdir::TestDir;
use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(name = "lobstah")]
struct Wrap {
    #[command(subcommand)]
    command: Sub,
}

#[derive(Subcommand)]
enum Sub {
    Lead(LeadArgs),
}

fn parse(argv: &[&str]) -> LeadArgs {
    let all = std::iter::once("lobstah").chain(["lead"]).chain(argv.iter().copied());
    let Sub::Lead(a) = Wrap::try_parse_from(all).unwrap().command;
    a
}

fn strings(args: &[&str]) -> Vec<String> {
    args.iter().map(|a| (*a).to_owned()).collect()
}

fn plan_of(args: &[&str]) -> (Vec<String>, String) {
    plan(&strings(args), None)
}

fn touch(path: &Path) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, "agent").unwrap();
}

/// A home folder `h` with a project folder `h/p/q` under a temp folder.
struct Tree {
    root: TestDir,
    home: PathBuf,
    cwd: PathBuf,
}

fn tree() -> Tree {
    let root = TestDir::new();
    let (home, cwd) = (root.0.join("h"), root.0.join("h/p/q"));
    std::fs::create_dir_all(&cwd).unwrap();
    Tree { root, home, cwd }
}

fn check(t: &Tree) -> Result<(), String> {
    check_agent(&Where { home: Some(&t.home), cwd: &t.cwd, model: None }).map_err(|e| e.to_string())
}

fn start_in(t: &Tree, argv: &[&str]) -> (Result<ExitCode, String>, String) {
    let out = Sink::default();
    let at = Where { home: Some(&t.home), cwd: &t.cwd, model: None };
    let r = start(&parse(argv), &at, &HookEnv::default(), Terminal::NONE, &mut &out);
    (r.map_err(|e| e.to_string()), out.text())
}

#[test]
fn help_prints_the_usage_and_exits_0_before_any_check() {
    let t = tree();
    for flag in ["-h", "--help"] {
        let (r, out) = start_in(&t, &[flag]);
        assert!(r.is_ok_and(|c| c == ExitCode::SUCCESS));
        assert_eq!(out, USAGE);
    }
    let (r, out) = start_in(&t, &["--effort", "high", "--help"]);
    assert!(r.is_ok() && out == USAGE);
}

#[test]
fn help_after_a_double_dash_is_prompt_text() {
    let t = tree();
    let (r, out) = start_in(&t, &["--", "-h"]);
    assert_eq!(out, "");
    assert_eq!((r.unwrap_err().as_str(), out.as_str()), (MISSING, ""));
    assert!(!wants_help(&strings(&["do", "--", "--help"])));
}

#[test]
fn the_usage_text_is_exact() {
    assert_eq!(USAGE.lines().count(), 10);
    assert!(USAGE.starts_with("lead: start a task whose planning session delegates to worker agents\n\nusage: lobstah lead [claude flags] \"<prompt>\"\n\n"));
    assert!(USAGE.ends_with("Use \"--\" before a prompt that starts with \"-\".\n"));
}

#[test]
fn no_agent_file_fails_with_the_exact_text_before_any_task_call() {
    let t = tree();
    let (r, out) = start_in(&t, &["do x"]);
    assert_eq!(r.unwrap_err(), MISSING);
    assert_eq!(out, "");
    assert_eq!(
        MISSING,
        "lead: no lead.md found in ~/.claude/agents or a .claude/agents folder above this directory. Run `lobstah setup` to add it, or start the task with `lobstah new`"
    );
}

#[test]
fn the_home_agent_file_passes() {
    let t = tree();
    touch(&t.home.join(".claude/agents/lead.md"));
    assert_eq!(check(&t), Ok(()));
}

#[test]
fn a_project_agent_file_in_the_folder_or_a_parent_passes() {
    for at in ["h/p/q", "h/p"] {
        let t = tree();
        touch(&t.root.0.join(at).join(".claude/agents/lead.md"));
        assert_eq!(check(&t), Ok(()), "{at}");
    }
}

#[test]
fn a_folder_named_lead_md_does_not_count() {
    let t = tree();
    std::fs::create_dir_all(t.home.join(".claude/agents/lead.md")).unwrap();
    std::fs::create_dir_all(t.cwd.join(".claude/agents/lead.md")).unwrap();
    assert_eq!(check(&t).unwrap_err(), MISSING);
}

#[test]
fn the_search_stops_before_the_home_folder() {
    let t = tree();
    touch(&t.root.0.join(".claude/agents/lead.md"));
    assert_eq!(check(&t).unwrap_err(), MISSING);
}

#[test]
fn the_default_launch_args_are_the_agent_only() {
    assert_eq!(plan_of(&[]), (strings(&["--agent", "lead"]), String::new()));
}

#[test]
fn a_model_flag_replaces_the_default_in_both_forms() {
    assert_eq!(
        plan_of(&["--model", "opus", "do x"]),
        (strings(&["--agent", "lead", "--model", "opus"]), "do x".to_owned())
    );
    assert_eq!(plan_of(&["--model=opus"]).0, strings(&["--agent", "lead", "--model=opus"]));
    assert_eq!(plan_of(&["--agent", "other"]).0, strings(&["--agent", "other"]));
}

#[test]
fn a_trailing_model_with_no_value_does_not_replace_the_default() {
    assert_eq!(plan_of(&["--model"]).0, strings(&["--agent", "lead", "--model"]));
    assert_eq!(plan_of(&["--model="]).0, strings(&["--agent", "lead", "--model="]));
}

#[test]
fn a_value_flag_keeps_its_value_out_of_the_prompt() {
    let (launch, prompt) = plan_of(&["--effort", "high", "do", "the", "thing"]);
    assert_eq!(prompt, "do the thing");
    assert_eq!(launch[2..], strings(&["--effort", "high"])[..]);
}

#[test]
fn a_double_dash_sends_the_rest_to_the_prompt() {
    let (launch, prompt) = plan_of(&["--", "-dash", "prompt"]);
    assert_eq!(prompt, "-dash prompt");
    assert_eq!(launch, strings(&["--agent", "lead"]));
}

#[test]
fn other_flags_pass_through_and_a_lone_dash_is_a_word() {
    let (launch, prompt) = plan_of(&["--verbose", "-x", "-", "go", "  "]);
    assert_eq!(launch[2..], strings(&["--verbose", "-x"])[..]);
    assert_eq!(prompt, "- go");
    assert_eq!(plan_of(&["  ", " "]).1, "");
}

#[test]
fn the_prompt_is_never_a_launch_argument() {
    let (launch, prompt) = plan_of(&["--effort", "high", "secret prompt words"]);
    assert_eq!(prompt, "secret prompt words");
    assert!(launch.iter().all(|a| !a.contains("secret")));
}

#[test]
fn clap_hands_over_leading_flags_and_the_help_flag() {
    assert_eq!(parse(&["-h"]).joined(), strings(&["-h"]));
    assert_eq!(
        parse(&["--effort", "high", "--model=x", "do"]).joined(),
        strings(&["--effort", "high", "--model=x", "do"])
    );
}

#[test]
fn a_leading_double_dash_survives_the_parser() {
    assert_eq!(parse(&["--", "-dash", "prompt"]).joined(), strings(&["--", "-dash", "prompt"]));
    assert_eq!(parse(&["a", "--", "-b"]).joined(), strings(&["a", "--", "-b"]));
    assert_eq!(plan(&parse(&["--model", "x", "--", "-dash"]).joined(), None).1, "-dash");
}

#[test]
fn the_configured_planning_model_is_the_default_and_a_flag_still_wins() {
    let (launch, _) = plan(&strings(&["go"]), Some("opus"));
    assert_eq!(launch, ["--model", "opus", "--agent", "lead"]);
    let (launch, _) = plan(&strings(&["--model", "sonnet", "go"]), Some("opus"));
    assert_eq!(launch, ["--agent", "lead", "--model", "sonnet"]);
}
