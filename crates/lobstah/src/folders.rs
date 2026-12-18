//! Reads `config.yaml` for the task folder settings. Reading is the only effect.
//!
//! The file can hold private values. Nothing here prints or logs one.

use std::fs::File;
use std::io::{ErrorKind, Read};
use std::path::Path;

use lobstah_core::config::{self, MAX_BYTES};
use lobstah_core::folder::DEFAULT_TEMPLATE;
use lobstah_tasks::MoveCfg;

/// The file in the config directory.
pub const FILE_NAME: &str = "config.yaml";

/// What the folder plan needs. `root` is absolute and has no trailing slash.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Resolved {
    pub root: String,
    pub template: String,
}

/// What the config gave.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Loaded {
    /// No file, so no folder features.
    Absent,
    Plan(Resolved),
    /// The file is there and the feature is off. The text names the key and line, never a value.
    Off(String),
}

/// Expands a leading `~` and checks that the root is an absolute path.
fn expand(value: &str, home: Option<&str>) -> Result<String, &'static str> {
    let full = match (value, home) {
        ("~", Some(h)) => h.to_owned(),
        (v, Some(h)) if v.starts_with("~/") => format!("{h}{}", &v[1..]),
        (v, None) if v == "~" || v.starts_with("~/") => return Err("`~` needs the HOME variable"),
        (v, _) => v.to_owned(),
    };
    let trimmed = full.trim_end_matches('/');
    if full.contains('\0') || !full.starts_with('/') || trimmed.is_empty() {
        return Err("the path must be absolute");
    }
    Ok(trimmed.to_owned())
}

/// Reads the text. `Ok(None)` means no `workspace.tasks`, so the features are off.
///
/// # Errors
///
/// Fails with a reason that names a key and a line, for text the parser refuses or a root that is not absolute.
pub fn resolve(text: &str, home: Option<&str>) -> Result<Option<Resolved>, String> {
    let parsed = config::parse(text).map_err(|e| e.to_string())?;
    let Some(value) = parsed.tasks_root else { return Ok(None) };
    let root =
        expand(&value, home).map_err(|why| format!("workspace.tasks at line {}: {why}", parsed.tasks_root_line))?;
    let template = parsed.task_directory.unwrap_or_else(|| DEFAULT_TEMPLATE.to_owned());
    Ok(Some(Resolved { root, template }))
}

/// Reads at most the parser limit plus one byte, so a larger file is refused without being read whole.
/// A symlink to a regular file is followed. Any other file type is refused before the open.
///
/// # Errors
///
/// Fails when the file cannot be read or is not UTF-8, or with `InvalidInput` when it is not a regular file.
pub fn read_bounded(path: &Path) -> std::io::Result<String> {
    if !std::fs::metadata(path)?.is_file() {
        return Err(std::io::Error::new(ErrorKind::InvalidInput, "not a regular file"));
    }
    let mut text = String::new(); // no-mut: read_to_string needs &mut
    File::open(path)?.take(MAX_BYTES as u64 + 1).read_to_string(&mut text)?;
    Ok(text)
}

/// Loads the folder settings from the config directory.
pub fn load(config_dir: &Path, home: Option<&str>) -> Loaded {
    load_file(&config_dir.join(FILE_NAME), home)
}

/// The `tasks.archive_dir` text. A missing key, a blank value or any read problem gives the default.
pub fn archive_dir(config_dir: &Path) -> String {
    read_bounded(&config_dir.join(FILE_NAME))
        .ok()
        .and_then(|text| config::parse(&text).ok())
        .and_then(|c| c.archive_dir)
        .filter(|d| !d.trim().is_empty())
        .unwrap_or_else(|| "{tasks}/archive/{yyyy}".to_owned())
}

/// `tasks.archive_folder` and `tasks.rename_folder`. A missing key means on. A read problem means off.
pub fn move_flags(config_dir: &Path) -> MoveCfg {
    let parsed = read_bounded(&config_dir.join(FILE_NAME)).ok().and_then(|text| config::parse(&text).ok());
    parsed.map_or(MoveCfg::default(), |c| MoveCfg {
        archive: c.archive_folder.unwrap_or(true),
        rename: c.rename_folder.unwrap_or(true),
    })
}

/// The `tasks.lead_model` text. A missing key, a blank value or any read problem gives `None`.
pub fn lead_model(config_dir: &Path) -> Option<String> {
    read_bounded(&config_dir.join(FILE_NAME))
        .ok()
        .and_then(|text| config::parse(&text).ok())
        .and_then(|c| c.lead_model)
        .filter(|m| !m.trim().is_empty())
}

/// True when `tasks.create_folder` is `always`. Any read or parse problem means `on_demand`.
pub fn create_always(config_dir: &Path) -> bool {
    read_bounded(&config_dir.join(FILE_NAME))
        .ok()
        .and_then(|text| config::parse(&text).ok())
        .is_some_and(|c| c.create_folder == Some(config::CreateFolder::Always))
}

fn load_file(path: &Path, home: Option<&str>) -> Loaded {
    match read_bounded(path) {
        Err(e) if e.kind() == ErrorKind::NotFound => Loaded::Absent,
        Err(e) if e.kind() == ErrorKind::InvalidInput => Loaded::Off(format!("{FILE_NAME}: is not a regular file")),
        Err(_) => Loaded::Off(format!("{FILE_NAME}: cannot be read as text")),
        Ok(text) => match resolve(&text, home) {
            Ok(Some(r)) => Loaded::Plan(r),
            Ok(None) => Loaded::Absent,
            Err(reason) => Loaded::Off(reason),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ok(text: &str, home: Option<&str>) -> Option<Resolved> {
        resolve(text, home).unwrap_or(None)
    }

    #[test]
    fn the_tilde_expands_and_the_template_defaults() {
        let r = ok("workspace:\n  tasks: ~/k/tasks/\n", Some("/h"))
            .unwrap_or(Resolved { root: String::new(), template: String::new() });
        assert_eq!(r.root, "/h/k/tasks");
        assert_eq!(r.template, DEFAULT_TEMPLATE);
    }

    #[test]
    fn a_blank_template_means_the_default() {
        let r = ok("workspace:\n  tasks: /a\n  task_directory:\n", None)
            .unwrap_or(Resolved { root: String::new(), template: String::new() });
        assert_eq!(r.template, DEFAULT_TEMPLATE);
    }

    #[test]
    fn no_root_means_off_without_an_error() {
        assert_eq!(resolve("tasks:\n  create_folder: always\n", None), Ok(None));
        assert_eq!(resolve("workspace:\n  tasks:\n", None), Ok(None));
        assert_eq!(resolve("workspace:\n  tasks: null\n", None), Ok(None));
    }

    #[test]
    fn a_relative_root_or_a_tilde_without_home_is_refused_with_the_line() {
        assert_eq!(
            resolve("\nworkspace:\n  tasks: rel/x\n", None),
            Err("workspace.tasks at line 3: the path must be absolute".to_owned())
        );
        assert!(resolve("workspace:\n  tasks: ~/x\n", None).is_err());
        assert!(resolve("workspace:\n  tasks: /\n", None).is_err());
    }

    #[test]
    fn a_bad_template_is_an_error_with_the_key() {
        let e = resolve("workspace:\n  tasks: /a\n  task_directory: '{x}-{slug}'\n", None);
        assert_eq!(e, Err("workspace.task_directory at line 3: the template has an unknown token".to_owned()));
        let e = resolve("workspace:\n  tasks: /a\n  task_directory: '{yyyy}'\n", None);
        assert_eq!(e, Err("workspace.task_directory at line 3: the template needs {slug}".to_owned()));
    }

    #[test]
    fn a_directory_in_place_of_the_file_turns_the_features_off() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"));
        assert_eq!(load_file(dir, None), Loaded::Off(format!("{FILE_NAME}: is not a regular file")));
        assert_eq!(read_bounded(dir).map_err(|e| e.kind()), Err(ErrorKind::InvalidInput));
    }

    #[test]
    fn a_missing_file_is_absent() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("no-such-config.yaml");
        assert_eq!(load_file(&path, None), Loaded::Absent);
    }

    #[test]
    fn a_regular_file_is_read() {
        let manifest = Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
        assert!(std::fs::metadata(&manifest).is_ok_and(|m| m.is_file()));
        assert!(read_bounded(&manifest).is_ok());
    }
}
