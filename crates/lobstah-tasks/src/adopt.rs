//! Adopts the folder of an imported task. Nothing is created, moved or written on disk.
//!
//! An imported path is adopted only when it is a direct child of the tasks root, or sits in the archive folder of that root
//! (`tasks.archive_dir` as `{tasks}/<static parts and {yyyy}/{mm}>`, then one folder name).
//! It must also be an existing directory that is not a symlink.

use crate::errors::AppError;
use crate::keep::{Probe, direct_child};
use crate::tasks::Tasks;
use lobstah_core::folder;
use lobstah_core::ids::TaskId;

fn digits(text: &str, n: usize) -> bool {
    text.len() == n && text.bytes().all(|b| b.is_ascii_digit())
}

/// Whether the folder name `have` fits the archive template part `want`.
pub(crate) fn fits(want: &str, have: &str) -> bool {
    match want {
        "{yyyy}" => digits(have, 4),
        "{mm}" => digits(have, 2),
        fixed => fixed == have,
    }
}

/// The lexical rule. `archive` is the `tasks.archive_dir` text.
///
/// A direct child of the root is a task folder, except the first folder of the archive layout: that one holds
/// archived task folders and is never a task folder itself.
pub(crate) fn allowed(root: &str, archive: &str, path: &str) -> bool {
    if !path.starts_with('/') {
        return false;
    }
    let template = archive.trim_end_matches('/').strip_prefix("{tasks}/");
    let want: Vec<&str> = template.map(|t| t.split('/').collect()).unwrap_or_default();
    if let Some(name) = direct_child(root, path) {
        return want.first().is_none_or(|first| !fits(first, name));
    }
    let Some(rest) = path.strip_prefix(root).and_then(|r| r.strip_prefix('/')) else { return false };
    let have: Vec<&str> = rest.split('/').collect();
    !want.is_empty()
        && have.len() == want.len() + 1
        && have.iter().all(|p| folder::check_name(p).is_ok())
        && want.iter().zip(&have).all(|(w, h)| fits(w, h))
}

/// The candidates to adopt, in order. A path two candidates share, or one another task holds, goes to nobody.
/// `is_dir` tells whether the path is an existing directory that is not a symlink.
fn chosen<'a>(
    (root, archive): (&str, &str),
    candidates: &'a [(TaskId, String)],
    claimed: &[(TaskId, String)],
    is_dir: impl Fn(&str) -> bool,
) -> Vec<&'a (TaskId, String)> {
    let alone =
        |p: &String| candidates.iter().filter(|(_, q)| q == p).count() == 1 && claimed.iter().all(|(_, q)| q != p);
    candidates.iter().filter(|(_, p)| alone(p) && allowed(root, archive, p) && is_dir(p)).collect()
}

impl Tasks {
    /// Adopts the folder of every imported task that has no path yet. Returns how many it adopted.
    ///
    /// It is idempotent: one query, then one `lstat` per candidate. A failure adopts nothing.
    pub fn adopt_imported(&self) -> usize {
        let Ok(_changing) = self.guard() else { return 0 };
        self.try_adopt().unwrap_or(0)
    }

    fn try_adopt(&self) -> Result<usize, AppError> {
        let Some(plan) = self.folders.as_ref() else { return Ok(0) };
        let Some(disk) = plan.disk.as_ref().filter(|d| d.root_usable(plan.root())) else { return Ok(0) };
        let (candidates, claimed) = (self.store.adopt_candidates()?, self.store.task_paths()?);
        let is_dir = |p: &str| disk.probe(p).is_ok_and(|probe| probe == Probe::Dir);
        let picked = chosen((plan.root(), &plan.archive), &candidates, &claimed, is_dir);
        Ok(picked.into_iter().filter(|(id, p)| self.store.adopt_path(id, p).is_ok()).count())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ARCHIVE: &str = "{tasks}/archive/{yyyy}";

    #[test]
    fn the_rule_takes_a_direct_child_and_the_archive_folder_only() {
        let ok = |p: &str| allowed("/r", ARCHIVE, p);
        assert!(ok("/r/a") && ok("/r/archive/2026/a") && ok("/r/archived") && ok("/r/2026"));
        for bad in [
            "a",
            "/other/a",
            "/r",
            "/r/",
            "/r/a/",
            "/r/a/b",
            "/r/../a",
            "/r/archive/26/a",
            "/r/archive/2026/a/b",
            "/r/archive",
            "/r/archive/2026",
        ] {
            assert!(!ok(bad), "{bad}");
        }
        // With a year folder directly under the root, the year folder is not a task folder.
        assert!(!allowed("/r", "{tasks}/{yyyy}", "/r/2026"));
        assert!(allowed("/r", "{tasks}/{yyyy}", "/r/2026/a") && allowed("/r", "{tasks}/{yyyy}", "/r/a"));
        // An archive folder outside the root adds nothing, and a direct child still counts.
        assert!(allowed("/r", "/elsewhere/{yyyy}", "/r/archive"));
        assert!(!allowed("/r", "/elsewhere/{yyyy}", "/elsewhere/2026/a"));
        assert!(allowed("/r", "{tasks}/old/{yyyy}/{mm}/", "/r/old/2026/09/a"));
        assert!(!allowed("/r", "{tasks}/old/{yyyy}/{mm}", "/r/old/2026/9/a"));
    }

    fn id(n: u8) -> TaskId {
        TaskId::parse(&format!("00000000-0000-4000-8000-0000000000{n:02}")).unwrap()
    }

    #[test]
    fn a_shared_or_held_path_goes_to_nobody_and_each_other_check_applies() {
        let c = |n: u8, p: &str| (id(n), p.to_owned());
        let cands = [
            c(1, "/r/a"),
            c(2, "/r/same"),
            c(3, "/r/same"),
            c(4, "/r/held"),
            c(5, "/out/x"),
            c(6, "/r/link"),
            c(7, "/r/archive/2026/z"),
        ];
        let claimed = [c(9, "/r/held")];
        let got = chosen(("/r", ARCHIVE), &cands, &claimed, |p| p != "/r/link");
        let ids: Vec<&TaskId> = got.iter().map(|(i, _)| i).collect();
        assert_eq!(ids, [&id(1), &id(7)]);
    }
}
