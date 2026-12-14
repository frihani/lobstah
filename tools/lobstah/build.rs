//! Passes the commit, build time and toolchain to the crate as `LOBSTAH_BUILD_*` values.
use std::io::Write;
use std::path::Path;
use std::process::Command;

const UNKNOWN: &str = "unknown";

fn main() {
    let dir = std::env::var("CARGO_MANIFEST_DIR").unwrap_or_default();
    let commit = run("git", &["rev-parse", "--short", "HEAD"], &dir).unwrap_or_else(|| UNKNOWN.to_owned());
    let epoch = std::env::var("SOURCE_DATE_EPOCH").ok().and_then(|s| s.trim().parse::<u64>().ok()).or_else(now);
    let rustc = std::env::var("RUSTC").ok().and_then(|p| run(&p, &["--version"], &dir));
    let number = rustc.as_deref().and_then(|v| v.split_whitespace().nth(1)).unwrap_or(UNKNOWN);
    let os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_else(|_| UNKNOWN.to_owned());
    let arch = std::env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_else(|_| UNKNOWN.to_owned());
    let mut lines =
        vec!["cargo:rerun-if-changed=build.rs".to_owned(), "cargo:rerun-if-env-changed=SOURCE_DATE_EPOCH".to_owned()]; // no-mut: lines are pushed
    for path in watched_git_paths(&dir) {
        lines.push(format!("cargo:rerun-if-changed={}", path.display()));
    }
    lines.push(format!("cargo:rustc-env=LOBSTAH_BUILD_COMMIT={commit}"));
    lines.push(format!("cargo:rustc-env=LOBSTAH_BUILD_EPOCH={}", epoch.map_or_else(String::new, |e| e.to_string())));
    lines.push(format!("cargo:rustc-env=LOBSTAH_BUILD_RUST={number} {os}/{arch}"));
    let mut out = std::io::stdout(); // no-mut: write needs a mutable handle
    for line in lines {
        if writeln!(out, "{line}").is_err() {
            return;
        }
    }
}

/// The files that change with a commit: HEAD, the branch ref it points to and `packed-refs`. Only paths that exist.
fn watched_git_paths(dir: &str) -> Vec<std::path::PathBuf> {
    let git_path = |name: &str| run("git", &["rev-parse", "--git-path", name], dir).map(|p| Path::new(dir).join(p));
    let mut names = vec!["HEAD".to_owned(), "packed-refs".to_owned()]; // no-mut: the branch ref is pushed
    names.extend(run("git", &["symbolic-ref", "-q", "HEAD"], dir));
    names.iter().filter_map(|n| git_path(n)).filter(|p| p.exists()).collect()
}

fn run(program: &str, args: &[&str], dir: &str) -> Option<String> {
    let out = Command::new(program).args(args).current_dir(dir).output().ok()?;
    let text = String::from_utf8(out.stdout).ok()?;
    let text = text.trim();
    (out.status.success() && !text.is_empty()).then(|| text.to_owned())
}

fn now() -> Option<u64> {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).ok().map(|d| d.as_secs())
}
