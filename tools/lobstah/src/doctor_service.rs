//! The `service` check of `doctor`: finds the service under any label and never suggests a second job.

use std::path::Path;

use crate::doctor_checks::{self as checks, Check};
use crate::doctor_facts::{Node, Place};
use crate::installed::Found;

const NAME: &str = "service";

/// What `doctor` says when several services are found.
pub const CHOOSE_HINT: &str = "run `lobstah setup --remove --label <label>` for the one to remove";

/// The services found in the service directory, and whether a label was named by `LOBSTAH_SERVICE_LABEL`.
#[derive(Clone, Debug, Default)]
pub struct Installed {
    pub named: bool,
    pub found: Vec<Found>,
}

fn list(found: &[Found]) -> String {
    let items: Vec<String> = found.iter().map(|f| format!("{} (label {})", f.file.display(), f.label)).collect();
    items.join(", ")
}

/// The label is named, its file is missing, and other services exist. A plain `setup` would add a second job.
fn named_but_missing(path: &Path, found: &[Found]) -> Check {
    let detail = format!("{} does not exist, but these services run lobstah: {}", path.display(), list(found));
    let fix = match found {
        [Found { problem: Some(why), .. }] => format!("{why}, or unset LOBSTAH_SERVICE_LABEL"),
        [one] => format!("set LOBSTAH_SERVICE_LABEL to {}", one.label),
        _ => format!("unset LOBSTAH_SERVICE_LABEL and choose one service; {CHOOSE_HINT}"),
    };
    Check::warn(NAME, detail, fix)
}

fn one_found(one: &Found, exe: &Path) -> Check {
    if let Some(why) = &one.problem {
        return Check::warn(NAME, why.clone(), "fix or remove the file by hand".to_owned());
    }
    if one.exe == exe.to_string_lossy() {
        return Check::ok(NAME, format!("{} (label {})", one.file.display(), one.label));
    }
    Check::warn(
        NAME,
        format!("{} names another binary", one.file.display()),
        format!("run `lobstah setup --label {}`", one.label),
    )
}

/// With a named label, the file of that label is judged. Without one, a lone service is judged, and
/// several services make the check warn. With nothing found, the default file is judged.
pub fn service(place: &Place, installed: &Installed, exe: Option<&Path>) -> Check {
    let (Some(exe), Ok((path, doc))) = (exe, place) else {
        return checks::service(place, exe);
    };
    if installed.named {
        return match (doc.node == Node::Missing, installed.found.is_empty()) {
            (true, false) => named_but_missing(path, &installed.found),
            _ => checks::service(place, Some(exe)),
        };
    }
    match installed.found.as_slice() {
        [] => checks::service(place, Some(exe)),
        [one] => one_found(one, exe),
        many => {
            let files: Vec<String> = many.iter().map(|f| f.file.display().to_string()).collect();
            Check::warn(NAME, format!("several services run lobstah: {}", files.join(", ")), CHOOSE_HINT.to_owned())
        }
    }
}

#[cfg(test)]
mod tests;
