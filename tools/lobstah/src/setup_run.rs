//! The `setup` command, acting part: writes the service file and runs the service manager.
//!
//! `setup_io` runs the manager through the `Runner` trait, so unit tests never start a real one.

use std::error::Error;
use std::fs::{self, DirBuilder};
use std::io::{self, Write};
use std::os::unix::fs::DirBuilderExt;
use std::path::Path;

use crate::output;
use crate::setup::{Cmd, Inputs, Platform, Target};
use crate::setup_file::{Tools, find_tools, log_dir, render};
use crate::setup_io::{ProcessRunner, Runner, backup_path, read_existing, run_cmd, run_load, write_atomic};

/// Install or remove.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Install,
    Remove,
}

/// Do the work or only show it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Apply,
    DryRun,
}

pub fn action(remove: bool) -> Action {
    if remove { Action::Remove } else { Action::Install }
}

pub fn mode(dry_run: bool) -> Mode {
    if dry_run { Mode::DryRun } else { Mode::Apply }
}

fn ensure_log_dir(out: &mut impl Write, state: &Path) -> Result<(), Box<dyn Error>> {
    let logs = log_dir(state);
    if logs.is_dir() {
        return Ok(());
    }
    DirBuilder::new().recursive(true).mode(0o700).create(&logs)?;
    output::line(out, &format!("created {}", logs.display()))?;
    Ok(())
}

fn show_dry_run(out: &mut impl Write, target: &Target, text: &str, cmds: &[Cmd]) -> io::Result<()> {
    output::line(out, "dry run: nothing is written and no command runs")?;
    output::line(out, &format!("target: {}", target.file.display()))?;
    output::line(out, "file text:")?;
    output::text(out, text)?;
    output::line(out, "commands:")?;
    cmds.iter().try_for_each(|c| output::line(out, &format!("  {c}")))
}

/// Installs the service. Every refusal happens before the first change.
///
/// # Errors
///
/// Fails when a tool is missing, a label or path is bad, a file cannot be written or a command fails.
pub fn install(
    out: &mut impl Write,
    inputs: &Inputs,
    flag_label: Option<&str>,
    mode: Mode,
    runner: &impl Runner,
) -> Result<(), Box<dyn Error>> {
    let target = crate::installed::choose_install_target(out, inputs, flag_label)?;
    let tools: Tools = find_tools(&inputs.path_var)?;
    let text = render(inputs, &target, &tools)?;
    let old = read_existing(&target.file)?;
    let stop = target.stop();
    if mode == Mode::DryRun {
        let cmds: Vec<Cmd> = std::iter::once(stop).chain(target.load()).collect();
        return Ok(show_dry_run(out, &target, &text, &cmds)?);
    }
    ensure_log_dir(out, &inputs.state)?;
    run_cmd(out, runner, &stop)?;
    if let Some(old_text) = old.filter(|t| *t != text) {
        let bak = backup_path(&target.file);
        write_atomic(&bak, &old_text)?;
        output::line(out, &format!("backed up the old file to {}", bak.display()))?;
    }
    write_atomic(&target.file, &text)?;
    output::line(out, &format!("wrote {}", target.file.display()))?;
    for cmd in target.load() {
        run_load(out, runner, &cmd, inputs.retry_wait)
            .map_err(|e| format!("{e}; the file is at {}; run `lobstah setup` again", target.file.display()))?;
    }
    Ok(())
}

/// Unloads the job and removes its file. A missing file is not an error, but the old job is still stopped.
///
/// # Errors
///
/// Fails when a command fails or the file cannot be removed.
pub fn remove(
    out: &mut impl Write,
    inputs: &Inputs,
    flag_label: Option<&str>,
    mode: Mode,
    runner: &impl Runner,
) -> Result<(), Box<dyn Error>> {
    let target = crate::installed::choose_target(out, inputs, flag_label)?;
    let exists = target.file.exists();
    let cmds: Vec<Cmd> = if exists {
        std::iter::once(target.unload()).chain(target.after_remove()).collect()
    } else {
        vec![target.stop()]
    };
    if !exists {
        output::line(out, &format!("nothing to remove: {} does not exist", target.file.display()))?;
    }
    if mode == Mode::DryRun {
        output::line(out, "dry run: nothing is removed and no command runs")?;
        output::line(out, &format!("target: {}", target.file.display()))?;
        output::line(out, "commands:")?;
        cmds.iter().try_for_each(|c| output::line(out, &format!("  {c}")))?;
        return Ok(());
    }
    run_cmd(out, runner, &cmds[0])?;
    if exists {
        fs::remove_file(&target.file)?;
        output::line(out, &format!("removed {}", target.file.display()))?;
    }
    cmds.iter().skip(1).try_for_each(|c| run_cmd(out, runner, c))
}

/// Runs `setup` against the real environment and the real service manager (or the overrides).
///
/// # Errors
///
/// Fails with the refusal or error of the chosen action.
pub fn command(
    out: &mut impl Write,
    exe: Option<&Path>,
    flag_label: Option<&str>,
    action: Action,
    mode: Mode,
    non_interactive: bool,
    stdin: &mut impl io::Read,
) -> Result<(), Box<dyn Error>> {
    let uid = rustix::process::getuid().as_raw();
    let inputs = Inputs::resolve(Platform::current(), exe, uid, |n| std::env::var_os(n), |p| p.is_dir())?;
    if action == Action::Install && mode == Mode::Apply {
        crate::setup_telegram::gate(out, stdin, non_interactive, find_tools(&inputs.path_var).map(drop))?;
    }
    if action == Action::Install {
        let seed = crate::setup_seed::step;
        return crate::setup_seed::around(out, mode, seed, |o| install(o, &inputs, flag_label, mode, &ProcessRunner));
    }
    remove(out, &inputs, flag_label, mode, &ProcessRunner)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::output::sink::Sink;
    use crate::setup_io::Outcome;
    use crate::testdir::TestDir;
    use std::cell::RefCell;
    use std::ffi::OsString;
    use std::os::unix::fs::PermissionsExt;
    use std::path::PathBuf;

    /// Records each command and answers with the next code, or 0.
    struct Fake {
        calls: RefCell<Vec<String>>,
        codes: RefCell<Vec<i32>>,
    }

    impl Fake {
        fn new(codes: &[i32]) -> Self {
            Self { calls: RefCell::new(Vec::new()), codes: RefCell::new(codes.to_vec()) }
        }
        fn calls(&self) -> Vec<String> {
            self.calls.borrow().clone()
        }
    }

    impl Runner for Fake {
        fn run(&self, cmd: &Cmd) -> io::Result<Outcome> {
            self.calls.borrow_mut().push(cmd.to_string());
            let code = if self.codes.borrow().is_empty() { 0 } else { self.codes.borrow_mut().remove(0) };
            Ok(Outcome { code: Some(code), stderr: "boom".to_owned() })
        }
    }

    struct Scratch {
        dir: TestDir,
        path: OsString,
    }

    fn sandbox() -> Scratch {
        let dir = TestDir::new();
        let bin = dir.0.join("bin");
        fs::create_dir_all(&bin).unwrap();
        for tool in ["tmux", "claude"] {
            fs::write(bin.join(tool), "#!/bin/sh\n").unwrap();
            fs::set_permissions(bin.join(tool), fs::Permissions::from_mode(0o755)).unwrap();
        }
        Scratch { path: bin.into_os_string(), dir }
    }

    fn inputs(b: &Scratch, platform: Platform) -> Inputs {
        let root = b.dir.0.to_string_lossy().into_owned();
        let pairs = [
            ("HOME", root.clone()),
            ("LOBSTAH_SERVICE_DIR", format!("{root}/svc")),
            ("LOBSTAH_STATE_DIR", format!("{root}/state")),
            ("PATH", b.path.to_string_lossy().into_owned()),
            ("LOBSTAH_SETUP_RETRY_MS", "0".to_owned()),
        ];
        let lookup = move |n: &str| pairs.iter().find(|(k, _)| *k == n).map(|(_, v)| OsString::from(v));
        let exe = PathBuf::from("/opt/bin/lobstah");
        Inputs::resolve(platform, Some(&exe), 501, lookup, |_| false).unwrap()
    }

    fn unit(b: &Scratch) -> PathBuf {
        b.dir.0.join("svc/lobstah.service")
    }

    #[test]
    fn install_stops_the_old_job_on_a_first_run_then_writes_and_loads() {
        let b = sandbox();
        let (fake, out) = (Fake::new(&[]), Sink::default());
        install(&mut &out, &inputs(&b, Platform::Linux), None, Mode::Apply, &fake).unwrap();
        let want = [
            "systemctl --user stop lobstah.service",
            "systemctl --user daemon-reload",
            "systemctl --user enable --now lobstah.service",
        ];
        assert_eq!(fake.calls(), want);
        assert!(fs::read_to_string(unit(&b)).unwrap().contains("ExecStart=\"/opt/bin/lobstah\" daemon"));
        assert_eq!(fs::metadata(unit(&b)).unwrap().permissions().mode() & 0o777, 0o644);
        assert!(b.dir.0.join("state/logs").is_dir());
        assert!(!backup_path(&unit(&b)).exists());
        let lines = out.text();
        assert!(lines.contains("wrote ") && lines.contains("ran: systemctl --user daemon-reload"), "{lines}");
    }

    #[test]
    fn install_replaces_a_file_stops_first_and_keeps_one_backup_when_content_differs() {
        let b = sandbox();
        fs::create_dir_all(b.dir.0.join("svc")).unwrap();
        fs::write(unit(&b), "old text\n").unwrap();
        let (fake, out) = (Fake::new(&[5]), Sink::default());
        install(&mut &out, &inputs(&b, Platform::Linux), None, Mode::Apply, &fake).unwrap();
        assert_eq!(fake.calls()[0], "systemctl --user stop lobstah.service");
        assert_eq!(fake.calls().len(), 3);
        assert_eq!(fs::read_to_string(backup_path(&unit(&b))).unwrap(), "old text\n");
        assert!(out.text().contains("not loaded, ignored"), "{}", out.text());
        // A second run has the same content, so the backup keeps the first old text.
        install(&mut &out, &inputs(&b, Platform::Linux), None, Mode::Apply, &Fake::new(&[])).unwrap();
        assert_eq!(fs::read_to_string(backup_path(&unit(&b))).unwrap(), "old text\n");
    }

    #[test]
    fn a_failed_stop_that_is_not_a_not_loaded_code_changes_nothing() {
        let b = sandbox();
        fs::create_dir_all(b.dir.0.join("svc")).unwrap();
        fs::write(unit(&b), "old text\n").unwrap();
        let (fake, out) = (Fake::new(&[1]), Sink::default());
        let e = install(&mut &out, &inputs(&b, Platform::Linux), None, Mode::Apply, &fake).unwrap_err();
        assert!(e.to_string().contains("failed (exit 1): boom"), "{e}");
        assert_eq!(fs::read_to_string(unit(&b)).unwrap(), "old text\n");
        assert_eq!(fake.calls().len(), 1);
    }

    #[test]
    fn macos_install_boots_out_the_old_job_then_bootstraps() {
        let b = sandbox();
        let plist = b.dir.0.join("svc/com.lobstah.daemon.plist");
        fs::create_dir_all(b.dir.0.join("svc")).unwrap();
        fs::write(&plist, "old").unwrap();
        let (fake, out) = (Fake::new(&[113]), Sink::default());
        install(&mut &out, &inputs(&b, Platform::Macos), None, Mode::Apply, &fake).unwrap();
        let want = [
            "launchctl bootout gui/501/com.lobstah.daemon".to_owned(),
            "launchctl enable gui/501/com.lobstah.daemon".to_owned(),
            format!("launchctl bootstrap gui/501 {}", plist.display()),
        ];
        assert_eq!(fake.calls(), want);
        assert!(fs::read_to_string(&plist).unwrap().contains("AbandonProcessGroup"));
    }

    fn bootstraps(fake: &Fake) -> usize {
        fake.calls().iter().filter(|c| c.starts_with("launchctl bootstrap")).count()
    }

    #[test]
    fn macos_install_with_no_file_still_boots_out_and_enables_before_bootstrap() {
        let b = sandbox();
        let (fake, out) = (Fake::new(&[3]), Sink::default());
        install(&mut &out, &inputs(&b, Platform::Macos), None, Mode::Apply, &fake).unwrap();
        let verbs: Vec<String> = fake.calls().iter().filter_map(|c| c.split(' ').nth(1).map(str::to_owned)).collect();
        assert_eq!(verbs, ["bootout", "enable", "bootstrap"]);
    }

    #[test]
    fn macos_bootstrap_is_tried_again_on_exit_5_and_succeeds_on_a_later_try() {
        let b = sandbox();
        let (fake, out) = (Fake::new(&[0, 0, 5, 5, 0]), Sink::default());
        install(&mut &out, &inputs(&b, Platform::Macos), None, Mode::Apply, &fake).unwrap();
        assert_eq!(bootstraps(&fake), 3);
        let text = out.text();
        assert_eq!(text.lines().filter(|l| l.starts_with("retry ")).count(), 2, "{text}");
        assert!(text.contains("retry 1 of 5: launchctl bootstrap"), "{text}");
    }

    #[test]
    fn macos_bootstrap_gives_up_after_five_retries_and_keeps_the_file() {
        let b = sandbox();
        let (fake, out) = (Fake::new(&[0, 0, 5, 5, 5, 5, 5, 5, 5]), Sink::default());
        let e = install(&mut &out, &inputs(&b, Platform::Macos), None, Mode::Apply, &fake).unwrap_err();
        assert_eq!(bootstraps(&fake), 6);
        assert_eq!(out.text().lines().filter(|l| l.starts_with("retry ")).count(), 5, "{}", out.text());
        let msg = e.to_string();
        assert!(msg.contains("exit 5") && msg.contains("com.lobstah.daemon.plist"), "{msg}");
        assert!(msg.contains("run `lobstah setup` again"), "{msg}");
        assert!(b.dir.0.join("svc/com.lobstah.daemon.plist").exists());
    }

    #[test]
    fn macos_bootstrap_does_not_retry_other_codes_and_linux_never_retries() {
        let b = sandbox();
        let fake = Fake::new(&[0, 0, 1]);
        install(&mut &Sink::default(), &inputs(&b, Platform::Macos), None, Mode::Apply, &fake).unwrap_err();
        assert_eq!(bootstraps(&fake), 1);
        let fake = Fake::new(&[0, 0, 5]);
        install(&mut &Sink::default(), &inputs(&b, Platform::Linux), None, Mode::Apply, &fake).unwrap_err();
        assert_eq!(fake.calls().len(), 3);
    }

    #[test]
    fn a_failed_load_names_the_file_that_was_written() {
        let b = sandbox();
        let fake = Fake::new(&[0, 0, 1]);
        let e = install(&mut &Sink::default(), &inputs(&b, Platform::Linux), None, Mode::Apply, &fake).unwrap_err();
        assert!(e.to_string().contains("lobstah.service"), "{e}");
        assert!(unit(&b).exists());
    }

    #[test]
    fn dry_run_shows_the_plan_and_changes_nothing() {
        let b = sandbox();
        let (fake, out) = (Fake::new(&[]), Sink::default());
        install(&mut &out, &inputs(&b, Platform::Linux), None, Mode::DryRun, &fake).unwrap();
        let text = out.text();
        assert!(text.contains(&format!("target: {}", unit(&b).display())), "{text}");
        assert!(
            text.contains("ExecStart=") && text.contains("  systemctl --user enable --now lobstah.service"),
            "{text}"
        );
        assert!(fake.calls().is_empty());
        assert!(!b.dir.0.join("svc").exists() && !b.dir.0.join("state").exists());
    }

    #[test]
    fn a_missing_tool_refuses_before_any_change() {
        let b = sandbox();
        fs::remove_file(PathBuf::from(&b.path).join("claude")).unwrap();
        let (fake, out) = (Fake::new(&[]), Sink::default());
        let e = install(&mut &out, &inputs(&b, Platform::Linux), None, Mode::Apply, &fake).unwrap_err();
        assert!(e.to_string().contains("claude was not found"), "{e}");
        assert!(fake.calls().is_empty() && out.text().is_empty());
        assert!(!b.dir.0.join("svc").exists() && !b.dir.0.join("state").exists());
    }

    #[test]
    fn remove_unloads_then_deletes_and_reloads_systemd() {
        let b = sandbox();
        fs::create_dir_all(b.dir.0.join("svc")).unwrap();
        fs::write(unit(&b), "x").unwrap();
        let (fake, out) = (Fake::new(&[]), Sink::default());
        remove(&mut &out, &inputs(&b, Platform::Linux), None, Mode::Apply, &fake).unwrap();
        assert_eq!(fake.calls(), ["systemctl --user disable --now lobstah.service", "systemctl --user daemon-reload"]);
        assert!(!unit(&b).exists());
    }

    #[test]
    fn remove_of_a_missing_file_says_so_and_still_stops_the_job() {
        let b = sandbox();
        let (fake, out) = (Fake::new(&[]), Sink::default());
        remove(&mut &out, &inputs(&b, Platform::Macos), None, Mode::Apply, &fake).unwrap();
        assert!(out.text().starts_with("nothing to remove: "), "{}", out.text());
        assert_eq!(fake.calls(), ["launchctl bootout gui/501/com.lobstah.daemon"]);
        assert!(out.text().contains("ran: launchctl bootout"), "{}", out.text());
        let (fake, out) = (Fake::new(&[5]), Sink::default());
        remove(&mut &out, &inputs(&b, Platform::Linux), None, Mode::Apply, &fake).unwrap();
        assert_eq!(fake.calls(), ["systemctl --user stop lobstah.service"]);
        assert!(out.text().contains("not loaded, ignored"), "{}", out.text());
    }

    #[test]
    fn remove_dry_run_keeps_the_file() {
        let b = sandbox();
        fs::create_dir_all(b.dir.0.join("svc")).unwrap();
        fs::write(unit(&b), "x").unwrap();
        let (fake, out) = (Fake::new(&[]), Sink::default());
        remove(&mut &out, &inputs(&b, Platform::Linux), None, Mode::DryRun, &fake).unwrap();
        assert!(unit(&b).exists() && fake.calls().is_empty());
        assert!(out.text().contains("  systemctl --user disable --now lobstah.service"));
    }

    #[test]
    fn flags_become_choices() {
        assert_eq!((action(true), action(false)), (Action::Remove, Action::Install));
        assert_eq!((mode(true), mode(false)), (Mode::DryRun, Mode::Apply));
    }
}
