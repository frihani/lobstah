//! Finds the Lobstah services already installed, so `setup` and `doctor` reuse their label.
//!
//! The scan reads text only. It never calls `launchctl` or `systemctl`.
//! It does not parse XML or systemd syntax in full. See `parse_plist` and `parse_unit` for what it handles.

use std::error::Error;
use std::fmt;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use crate::output;
use crate::setup::{Inputs, Platform, Target};

const PROGRAM: &str = "lobstah";
const ARGUMENT: &str = "daemon";
/// A service file larger than this is skipped.
const MAX_FILE: u64 = 64 * 1024;
const BY_HAND: &str = "fix or remove the file by hand";

/// One installed service that runs `lobstah daemon`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    pub file: PathBuf,
    /// The launchd label, or the unit file name on Linux. It is what `--label` takes.
    pub label: String,
    /// The binary the file runs.
    pub exe: String,
    /// Why the label cannot be used for `setup` or in a fix line. Names the file.
    pub problem: Option<String>,
}

/// What to do when the labels of several services are all unnamed.
pub const CHOOSE_HINT: &str = "pass --label to choose one, or remove one with `lobstah setup --remove --label <label>`";

/// Why the label cannot be chosen.
#[derive(Debug, PartialEq, Eq)]
pub struct Several(pub Vec<String>);

impl fmt::Display for Several {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "several Lobstah services are installed ({}); {CHOOSE_HINT}", self.0.join(", "))
    }
}

impl Error for Several {}

fn unescape_xml(text: &str) -> String {
    text.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&amp;", "&")
}

fn unescape_unit(text: &str) -> String {
    text.replace("\\\"", "\"").replace("\\\\", "\\").replace("%%", "%").replace("$$", "$")
}

/// Takes one word: a quoted one with escapes, or one that ends at a space. Returns it and the rest.
fn word(text: &str) -> Option<(String, &str)> {
    let text = text.trim_start();
    let Some(body) = text.strip_prefix('"') else {
        let end = text.find(char::is_whitespace).unwrap_or(text.len());
        let (head, rest) = text.split_at(end);
        return (!head.is_empty()).then(|| (head.to_owned(), rest));
    };
    let end = body
        .char_indices()
        .scan(false, |escaped, (i, c)| {
            let closes = !*escaped && c == '"';
            *escaped = !*escaped && c == '\\';
            Some((i, closes))
        })
        .find(|(_, closes)| *closes)
        .map(|(i, _)| i)?;
    let (head, rest) = body.split_at(end);
    Some((unescape_unit(head), rest.get(1..).unwrap_or_default()))
}

fn runs_lobstah(exe: &str, arg: &str, this: Option<&Path>) -> bool {
    let is_lobstah = Path::new(exe).file_name().is_some_and(|n| n == PROGRAM) || this == Some(Path::new(exe));
    is_lobstah && arg == ARGUMENT
}

/// Reads the text after `<key>name</key>`.
fn after_key<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    text.split_once(&format!("<key>{key}</key>")).map(|(_, rest)| rest.trim_start())
}

/// The first two strings of `ProgramArguments`, and the `Label` or the file stem.
///
/// Handles any key order and any whitespace. Does not handle CDATA, comments that hold tags, or entities
/// other than the five XML ones.
fn parse_plist(stem: &str, text: &str, this: Option<&Path>) -> Option<(String, String)> {
    let array = after_key(text, "ProgramArguments")?.strip_prefix("<array>")?.split_once("</array>")?.0;
    // no-mut: next() takes the two strings
    let mut items =
        array.split("<string>").skip(1).filter_map(|p| p.split_once("</string>")).map(|(s, _)| unescape_xml(s));
    let (exe, arg) = (items.next()?, items.next()?);
    let label = after_key(text, "Label")
        .and_then(|r| r.strip_prefix("<string>"))
        .and_then(|r| r.split_once("</string>"))
        .map_or_else(|| stem.to_owned(), |(l, _)| unescape_xml(l));
    runs_lobstah(&exe, &arg, this).then_some((label, exe))
}

/// The program of the first `ExecStart=` line, with the unit file name as label.
///
/// Handles a quoted or plain first word and the `-@+!:` prefixes. Does not handle `\x` escapes, a command
/// split over lines, or drop-in files.
fn parse_unit(name: &str, text: &str, this: Option<&Path>) -> Option<(String, String)> {
    let value = text.lines().find_map(|l| l.trim().strip_prefix("ExecStart="))?;
    let (exe, rest) = word(value.trim_start_matches(['-', '@', '+', '!', ':']))?;
    let (arg, _) = word(rest)?;
    runs_lobstah(&exe, &arg, this).then_some((name.to_owned(), exe))
}

fn mismatch(file: &Path, label: &str, stem: &str) -> Option<String> {
    (label != stem).then(|| format!("{} has the label {label} but the file name {stem}; {BY_HAND}", file.display()))
}

/// Reads one service file's text. Returns `None` when the file does not run `lobstah daemon`.
///
/// On macOS the label comes from the `Label` key. `problem` is set when it differs from the file stem.
pub fn parse(platform: Platform, file: &Path, text: &str, this: Option<&Path>) -> Option<Found> {
    let name = file.file_name()?.to_str()?;
    let (label, exe, problem) = match platform {
        Platform::Macos => {
            let stem = name.strip_suffix(".plist")?;
            let (label, exe) = parse_plist(stem, text, this)?;
            let problem = mismatch(file, &label, stem);
            (label, exe, problem)
        }
        Platform::Linux => {
            let (label, exe) = parse_unit(name.strip_suffix(".service").map(|_| name)?, text, this)?;
            (label, exe, None)
        }
    };
    Some(Found { file: file.to_path_buf(), label, exe, problem })
}

/// Marks each service whose label fails the `setup` label check. A problem found earlier is kept.
pub fn annotate(inputs: &Inputs, found: Vec<Found>) -> Vec<Found> {
    let check = |f: Found| {
        let bad = Target::resolve(inputs, Some(&f.label)).is_err();
        let problem = f.problem.clone().or_else(|| {
            bad.then(|| format!("{} has the label {}, which is not valid; {BY_HAND}", f.file.display(), f.label))
        });
        Found { problem, ..f }
    };
    found.into_iter().map(check).collect()
}

fn wanted(platform: Platform, name: &str) -> bool {
    name.ends_with(match platform {
        Platform::Macos => ".plist",
        Platform::Linux => ".service",
    })
}

/// Reads a regular file of at most `MAX_FILE` bytes as text.
fn read_capped(path: &Path) -> Option<String> {
    let file = File::open(path).ok()?;
    file.metadata().ok()?.is_file().then_some(())?;
    let mut text = String::new(); // no-mut: read_to_string fills it
    file.take(MAX_FILE + 1).read_to_string(&mut text).ok()?;
    (text.len() as u64 <= MAX_FILE).then_some(text)
}

/// Scans `dir`. A missing directory, a file with another suffix, a large file or an unreadable file is skipped.
/// The result is sorted by file name.
pub fn scan_dir(platform: Platform, dir: &Path, this: Option<&Path>) -> Vec<Found> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut found: Vec<Found> = entries // no-mut: sorted below
        .filter_map(Result::ok)
        .filter(|e| e.file_name().to_str().is_some_and(|n| wanted(platform, n)))
        .filter_map(|e| {
            let path = e.path();
            parse(platform, &path, &read_capped(&path)?, this)
        })
        .collect();
    found.sort_by(|a, b| a.file.cmp(&b.file));
    found
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Use {
    Install,
    Remove,
}

/// The target of `setup --remove`. See `choose_install_target` for the rule.
///
/// # Errors
///
/// Fails on a bad label, with `Several` when two or more services are installed and none is named, or
/// when the one installed service has a label that `setup` cannot use.
pub fn choose_target(out: &mut impl Write, inputs: &Inputs, flag: Option<&str>) -> Result<Target, Box<dyn Error>> {
    choose(out, inputs, flag, Use::Remove)
}

/// The target of an install: the flag, then `LOBSTAH_SERVICE_LABEL`, then the one installed service, then the default.
///
/// With a named label, each other installed service is listed with a warning, and the install goes on.
///
/// # Errors
///
/// Same as `choose_target`.
pub fn choose_install_target(
    out: &mut impl Write,
    inputs: &Inputs,
    flag: Option<&str>,
) -> Result<Target, Box<dyn Error>> {
    choose(out, inputs, flag, Use::Install)
}

fn warn_others(out: &mut impl Write, found: &[Found], target: &Target) -> std::io::Result<()> {
    let others: Vec<&Found> = found.iter().filter(|f| f.file != target.file).collect();
    others.iter().try_for_each(|f| {
        output::line(out, &format!("another Lobstah service is installed: {} ({})", f.label, f.file.display()))
    })?;
    if others.is_empty() {
        return Ok(());
    }
    output::line(
        out,
        "two services will fight for the daemon lock; remove one with `lobstah setup --remove --label <label>`",
    )
}

fn choose(out: &mut impl Write, inputs: &Inputs, flag: Option<&str>, usage: Use) -> Result<Target, Box<dyn Error>> {
    let base = Target::resolve(inputs, flag)?;
    let dir = base.file.parent().unwrap_or(Path::new("."));
    let found = annotate(inputs, scan_dir(inputs.platform, dir, Some(&inputs.exe)));
    if flag.or(inputs.label_env.as_deref()).is_some() {
        if usage == Use::Install {
            warn_others(out, &found, &base)?;
        }
        return Ok(base);
    }
    match found.as_slice() {
        [] => Ok(base),
        [Found { problem: Some(why), .. }] => Err(why.clone().into()),
        [one] => {
            output::line(out, &format!("using the installed label {}", one.label))?;
            Ok(Target::resolve(inputs, Some(&one.label))?)
        }
        many => Err(Box::new(Several(many.iter().map(|f| f.label.clone()).collect()))),
    }
}

#[cfg(test)]
mod tests;
