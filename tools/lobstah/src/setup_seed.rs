//! The setup step that seeds the agent workspace with starter files (SPEC A5). It never overwrites a file.

use std::fs::{self, DirBuilder, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use lobstah_core::config::Agent;

use crate::hook_permission::start as hook_start;
use crate::setup_run::Mode;
use crate::{agent_files, output};

const FILE_MODE: u32 = 0o600;
const DIR_MODE: u32 = 0o700;

/// The starter files, in the order the Go build writes them. `BOOTSTRAP.md` is left out on purpose.
const TEMPLATES: [(&str, &str); 4] = [
    ("AGENTS.md", include_str!("templates/AGENTS.md")),
    ("IDENTITY.md", include_str!("templates/IDENTITY.md")),
    ("SOUL.md", include_str!("templates/SOUL.md")),
    ("USER.md", include_str!("templates/USER.md")),
];

/// The templates whose file is not in `root` yet. A stat error other than "not found" stops the scan.
fn missing(root: &Path) -> io::Result<Vec<(PathBuf, &'static str)>> {
    let mut found = Vec::new(); // no-mut: filled as the files are checked
    for (name, body) in TEMPLATES {
        let path = root.join(name);
        match fs::metadata(&path) {
            Ok(_) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => found.push((path, body)),
            Err(e) => return Err(e),
        }
    }
    Ok(found)
}

/// Makes `<root>/memory` and writes each missing template. Returns the paths it wrote.
///
/// # Errors
///
/// Fails when the folder or a file cannot be written. Files written before the failure stay.
pub fn seed(root: &Path) -> Result<Vec<PathBuf>, String> {
    DirBuilder::new()
        .recursive(true)
        .mode(DIR_MODE)
        .create(root.join("memory"))
        .map_err(|e| format!("create the agent workspace: {e}"))?;
    let mut written = Vec::new(); // no-mut: filled as the files are written
    for (path, body) in missing(root).map_err(|e| e.to_string())? {
        let made = OpenOptions::new().write(true).create_new(true).mode(FILE_MODE).open(&path);
        // no-mut: write_all needs a mutable handle
        match made.and_then(|mut f| f.write_all(body.as_bytes())) {
            Ok(()) => written.push(path),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(format!("write {}: {e}", path.display())),
        }
    }
    Ok(written)
}

/// The files `seed` would write. Writes nothing, and makes no folder.
fn plan(root: &Path) -> Result<Vec<PathBuf>, String> {
    Ok(missing(root).map_err(|e| e.to_string())?.into_iter().map(|(p, _)| p).collect())
}

/// Seeds `root`, or only lists the files when `mode` is a dry run. Lists go to `out`.
fn apply(out: &mut impl Write, root: &Path, mode: Mode) -> Result<(), String> {
    let (verb, paths) = match mode {
        Mode::Apply => ("wrote", seed(root)?),
        Mode::DryRun => ("would write", plan(root)?),
    };
    for path in paths {
        output::line(out, &format!("  {verb} {}", path.display())).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// The setup step. A failure goes to stderr and never stops the rest of setup, as in the Go build.
pub fn step(out: &mut impl Write, mode: Mode) {
    let dirs = crate::paths::Dirs::resolve(|name| std::env::var_os(name), |path| path.is_dir());
    let result = dirs.map_err(|e| e.to_string()).and_then(|dirs| {
        let config: Agent = hook_start::read_config(&dirs.config).ok_or("the config file could not be read")?;
        let home = std::env::var("HOME").ok();
        let env = std::env::var(agent_files::WORKSPACE_ENV).ok();
        let root = agent_files::workspace_root(&config, env.as_deref(), home.as_deref(), &dirs.config);
        apply(out, &root.ok_or("agent: no workspace path")?, mode)
    });
    if let Err(e) = result {
        let _ = output::line(&mut io::stderr(), &format!("lobstah: could not seed the agent workspace: {e}"));
    }
}

/// Runs `run` with the seed step. A real run seeds first. A dry run seeds last, so the plan header stays first.
pub fn around<W: Write, T>(out: &mut W, mode: Mode, seed: impl Fn(&mut W, Mode), run: impl FnOnce(&mut W) -> T) -> T {
    if mode == Mode::Apply {
        seed(out, mode);
    }
    let done = run(out);
    if mode == Mode::DryRun {
        seed(out, mode);
    }
    done
}

#[cfg(test)]
mod tests;
