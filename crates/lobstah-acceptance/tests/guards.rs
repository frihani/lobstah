//! Guard tests. They need no binary and never start a process.

#![expect(clippy::unwrap_used, reason = "tests may unwrap")]

use lobstah_acceptance::{
    ENV_KEYS, FORBIDDEN_SUBCOMMANDS, MAX_SOCKET_BYTES, Sandbox, forbidden_bases, refuse_base, unique_name, validate_env,
};
use std::fs;
use std::path::{Path, PathBuf};

fn fake_bin() -> PathBuf {
    PathBuf::from("/nonexistent/lobstah-under-test")
}

fn sandbox() -> Sandbox {
    let base = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("guards");
    Sandbox::create(&base, &fake_bin()).unwrap()
}

fn real_home() -> PathBuf {
    PathBuf::from(std::env::var_os("HOME").unwrap())
}

#[test]
fn env_holds_only_the_allowlist() {
    let sb = sandbox();
    let keys: Vec<&str> = sb.env().iter().map(|(k, _)| k.as_str()).collect();
    assert_eq!(keys.len(), ENV_KEYS.len());
    assert!(keys.iter().all(|k| ENV_KEYS.contains(k)));
    for live in ["LOBSTAH_SOCKET", "LOBSTAH_TASK_ID", "LOBSTAH_RUNTIME_ID", "TMUX", "TMUX_PANE"] {
        assert!(!keys.contains(&live), "{live} leaked");
    }
}

#[test]
fn env_values_do_not_copy_the_caller() {
    let sb = sandbox();
    for (k, v) in sb.env() {
        if let Some(caller) = std::env::var_os(k) {
            assert_ne!(caller.to_string_lossy(), *v, "{k} copied from the caller");
        }
    }
}

#[test]
fn every_path_is_inside_the_sandbox() {
    let sb = sandbox();
    let skip = ["LOBSTAH_TELEGRAM_ENABLED", "LOBSTAH_TMUX_SOCKET"];
    for (k, v) in sb.env().iter().filter(|(k, _)| !skip.contains(&k.as_str())) {
        assert!(Path::new(v).starts_with(sb.root()), "{k}={v}");
    }
    assert!(sb.socket().starts_with(sb.root()));
}

#[test]
fn socket_path_is_short() {
    let sb = sandbox();
    assert!(sb.socket().as_os_str().len() <= MAX_SOCKET_BYTES);
}

#[test]
fn path_dir_holds_only_tmux_and_git() {
    let sb = sandbox();
    let names: std::collections::BTreeSet<String> =
        fs::read_dir(sb.path_dir()).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    assert_eq!(names.into_iter().collect::<Vec<_>>(), ["git", "tmux"]);
    let path = sb.env().iter().find(|(k, _)| k == "PATH").unwrap();
    assert_eq!(Path::new(&path.1), sb.path_dir());
}

#[test]
fn refuses_the_real_home_as_base() {
    // Plan only: nothing is created if the rule regresses.
    let e = Sandbox::plan_base(&real_home(), &real_home()).unwrap_err().to_string();
    assert!(e.contains("real home"), "{e}");
    let here = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
    let e = Sandbox::plan_base(&here, &here).unwrap_err().to_string();
    assert!(e.contains("real home"), "{e}");
}

fn refusal(path: &str) -> Option<String> {
    refuse_base(Path::new(path), &forbidden_bases(&real_home())).err().map(|e| e.to_string())
}

#[test]
fn refuses_temp_folders_as_data() {
    for p in ["/tmp", "/tmp/x", "/private/tmp/x", "/var/tmp/x", "/private/var/tmp/x"] {
        let e = refusal(p).unwrap_or_default();
        assert!(e.contains("temp folder"), "{p}: {e}");
    }
}

#[test]
fn allows_per_user_temp_like_directories() {
    assert!(refusal("/home/someone/.cache/scratch/x").is_none());
    assert!(refusal("/private/var/folders/ab/cd/T/x").is_none());
}

#[test]
fn unique_names_never_repeat_across_threads() {
    let all: Vec<String> = (0..8)
        .map(|_| std::thread::spawn(|| (0..1000).map(|_| unique_name()).collect::<Vec<_>>()))
        .collect::<Vec<_>>()
        .into_iter()
        .flat_map(|h| h.join().unwrap())
        .collect();
    let set: std::collections::BTreeSet<&String> = all.iter().collect();
    assert_eq!(set.len(), all.len());
    assert!(all.iter().all(|n| n.len() <= 12));
}

#[test]
fn temp_rule_compares_whole_components() {
    assert!(refusal("/tmpfoo").is_none());
    assert!(refusal("/private/tmpfoo/x").is_none());
    let list = [PathBuf::from("/tmp")];
    assert!(refuse_base(Path::new("/tmpfoo"), &list).is_ok());
    assert!(refuse_base(Path::new("/tmp/x"), &list).is_err());
    assert!(refuse_base(Path::new("/tmp"), &list).is_err());
}

#[test]
fn refuses_the_live_directories_as_data() {
    let home = real_home();
    for d in [".lobstah", ".local/state/lobstah", ".config/lobstah"] {
        for p in [home.join(d), home.join(d).join("sub")] {
            let e = refusal(&p.to_string_lossy()).unwrap_or_default();
            assert!(e.contains("live lobstah directory"), "{p:?}: {e}");
        }
    }
    assert!(refusal(&home.join(".lobstah-other").to_string_lossy()).is_none());
}

#[test]
fn refuses_a_base_under_tmp() {
    let home = real_home();
    let e = Sandbox::plan_base(Path::new("/tmp/lobstah-acc-guard"), &home).unwrap_err().to_string();
    assert!(e.contains("temp folder"), "{e}");
}

#[test]
fn refuses_a_missing_override() {
    let sb = sandbox();
    for key in ENV_KEYS {
        let env: Vec<(String, String)> = sb.env().iter().filter(|(k, _)| k != key).cloned().collect();
        assert!(validate_env(&env, sb.root(), &real_home(), None).is_err(), "{key}");
    }
}

#[test]
fn refuses_an_outside_path_and_the_live_socket() {
    let sb = sandbox();
    let swap = |key: &str, val: &str| -> Vec<(String, String)> {
        sb.env().iter().map(|(k, v)| (k.clone(), if k == key { val.to_owned() } else { v.clone() })).collect()
    };
    let outside = real_home().join(".lobstah").to_string_lossy().into_owned();
    assert!(validate_env(&swap("LOBSTAH_CONFIG_DIR", &outside), sb.root(), &real_home(), None).is_err());
    assert!(validate_env(&swap("PATH", "/usr/bin"), sb.root(), &real_home(), None).is_err());
    assert!(validate_env(&swap("LOBSTAH_TELEGRAM_ENABLED", "true"), sb.root(), &real_home(), None).is_err());
    assert!(validate_env(sb.env(), sb.root(), &real_home(), Some(sb.socket())).is_err());
    assert!(validate_env(sb.env(), sb.root(), &real_home(), None).is_ok());
}

#[test]
fn cli_needs_a_ready_daemon() {
    let sb = sandbox();
    let e = sb.cli(&["list"]).unwrap_err().to_string();
    assert!(e.contains("not ready: no daemon has answered"), "{e}");
    assert!(!sb.root().join("out0").exists(), "a process was prepared");
}

#[test]
fn cli_refuses_forbidden_commands_before_any_spawn() {
    let sb = sandbox();
    assert_eq!(FORBIDDEN_SUBCOMMANDS, ["setup", "restart", "doctor", "lead", "run", "ensure"]);
    for sub in ["setup", "restart", "doctor", "lead", "run", "ensure"] {
        for args in [vec![sub], vec!["daemon", sub]] {
            let e = sb.cli(&args).unwrap_err().to_string();
            assert!(e.contains("forbidden"), "{args:?}: {e}");
        }
    }
    assert!(!sb.root().join("out0").exists(), "a process was prepared");
}

#[test]
fn tmux_socket_name_is_never_the_live_name() {
    let sb = sandbox();
    let swap = |val: &str| -> Vec<(String, String)> {
        sb.env()
            .iter()
            .map(|(k, v)| (k.clone(), if k == "LOBSTAH_TMUX_SOCKET" { val.to_owned() } else { v.clone() }))
            .collect()
    };
    let name = sb.env().iter().find(|(k, _)| k == "LOBSTAH_TMUX_SOCKET").unwrap();
    assert!(name.1.starts_with("acc-"));
    assert!(validate_env(sb.env(), sb.root(), &real_home(), None).is_ok());
    for bad in ["lobstah", "", "acc-", "other"] {
        assert!(validate_env(&swap(bad), sb.root(), &real_home(), None).is_err(), "{bad:?}");
    }
}

#[test]
fn tmpdir_is_inside_the_sandbox() {
    let sb = sandbox();
    let tmpdir = sb.env().iter().find(|(k, _)| k == "TMPDIR").unwrap();
    assert!(ENV_KEYS.contains(&"TMPDIR"));
    assert_eq!(Path::new(&tmpdir.1), sb.root().join("t"));
    assert!(sb.root().join("t").is_dir());
}

#[test]
fn refuses_the_filesystem_root() {
    assert_eq!(refusal("/").unwrap_or_default(), "harness: the sandbox base must not be the filesystem root");
    assert!(refuse_base(Path::new("/"), &[]).is_err());
    let e = Sandbox::plan_base(Path::new("/"), &real_home()).unwrap_err().to_string();
    assert!(e.contains("filesystem root"), "{e}");
}

#[test]
fn refuses_a_symlink_into_the_temp_folder() {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("guards-link");
    fs::create_dir_all(&dir).unwrap();
    // Plan only: nothing is created outside the cargo target directory.
    let (name, target) = ("to-slash-tmp", PathBuf::from("/tmp"));
    let link = dir.join(name);
    let _ = fs::remove_file(&link);
    std::os::unix::fs::symlink(&target, &link).unwrap();
    let direct = Sandbox::plan_base(&link, &real_home()).err().map(|e| e.to_string());
    let nested = Sandbox::plan_base(&link.join("sub"), &real_home()).err().map(|e| e.to_string());
    fs::remove_file(&link).unwrap();
    assert!(direct.is_some_and(|e| e.contains("temp folder")), "{name} direct");
    assert!(nested.is_some_and(|e| e.contains("temp folder")), "{name} nested");
}

#[test]
fn sandbox_is_removed_on_drop() {
    let root = {
        let sb = sandbox();
        sb.root().to_path_buf()
    };
    assert!(!root.exists());
}
