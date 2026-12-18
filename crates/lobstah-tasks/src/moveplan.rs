//! Pure rules for the folder moves: where a folder sits, where it goes, and whether to move at all.

use crate::keep::direct_child;
use lobstah_core::folder;

const OUTSIDE: &str = "the archive dir is not inside the tasks root";

/// The parts of `tasks.archive_dir` after `{tasks}/`. `None` when the text does not start with `{tasks}/`.
pub(crate) fn template_parts(template: &str) -> Option<Vec<&str>> {
    let parts: Vec<&str> = template.trim_end_matches('/').strip_prefix("{tasks}/")?.split('/').collect();
    parts.iter().all(|p| !p.is_empty()).then_some(parts)
}

/// Year and month digits of an RFC 3339 time.
fn year_month(at: &str) -> Option<(&str, &str)> {
    let (y, m) = (at.get(0..4)?, at.get(5..7)?);
    let digits = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
    (digits(y) && digits(m) && at.get(4..5) == Some("-")).then_some((y, m))
}

/// The archive dir below the root, one name per part, with `{yyyy}` and `{mm}` from the task creation time (UTC).
///
/// # Errors
///
/// A fixed reason when the text is outside the root, has an unknown token or a bad part, or the time is bad.
pub(crate) fn archive_parts(template: &str, created_at: &str) -> Result<Vec<String>, &'static str> {
    let parts = template_parts(template).ok_or(OUTSIDE)?;
    let (y, m) = year_month(created_at).ok_or("the creation time is not valid")?;
    let render = |p: &&str| {
        let v = p.replace("{yyyy}", y).replace("{mm}", m);
        if v.contains(['{', '}']) {
            return Err("the archive dir has an unknown token");
        }
        folder::check_name(&v).map(|()| v).map_err(|_| "an archive dir part is not a valid name")
    };
    parts.iter().map(render).collect()
}

/// Where a task folder sits: the parts between the root and the folder, and the folder name.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Spot {
    pub parent: Vec<String>,
    pub name: String,
}

fn digits(text: &str, n: usize) -> bool {
    text.len() == n && text.bytes().all(|b| b.is_ascii_digit())
}

/// Whether the folder name `have` fits the archive template part `want`.
fn fits(want: &str, have: &str) -> bool {
    match want {
        "{yyyy}" => digits(have, 4),
        "{mm}" => digits(have, 2),
        fixed => fixed == have,
    }
}

/// The folder at `<root>/<archive parts fitting the template>/<name>`.
pub(crate) fn archived_spot(root: &str, template: &str, path: &str) -> Option<Spot> {
    let want = template_parts(template)?;
    let rest = path.strip_prefix(root)?.strip_prefix('/')?;
    let have: Vec<&str> = rest.split('/').collect();
    let ok = have.len() == want.len() + 1
        && have.iter().all(|p| folder::check_name(p).is_ok())
        && want.iter().zip(&have).all(|(w, h)| fits(w, h));
    let (name, parent) = have.split_last()?;
    ok.then(|| Spot { parent: parent.iter().map(|p| (*p).to_owned()).collect(), name: (*name).to_owned() })
}

/// A direct child of the root, or a folder in the archive dir.
pub(crate) fn spot(root: &str, template: &str, path: &str) -> Option<Spot> {
    match direct_child(root, path) {
        Some(name) => Some(Spot { parent: Vec::new(), name: name.to_owned() }),
        None => archived_spot(root, template, path),
    }
}

/// What the rules know before the disk is looked at.
pub(crate) struct Facts {
    pub enabled: bool,
    pub has_path: bool,
    pub located: bool,
    pub parts_ok: bool,
}

/// The decision of the table.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Verdict {
    Go,
    /// Nothing to move and nothing to say.
    Quiet,
    Stay(&'static str),
}

pub(crate) fn decide(f: &Facts) -> Verdict {
    if !f.enabled || !f.has_path {
        Verdict::Quiet
    } else if !f.located {
        Verdict::Stay("the stored path is not a task folder place")
    } else if !f.parts_ok {
        Verdict::Stay("the archive dir cannot be used")
    } else {
        Verdict::Go
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const AT: &str = "2026-09-07T14:05:09Z";
    const A: &str = "{tasks}/archive/{yyyy}";

    #[test]
    fn the_archive_dir_renders_or_is_refused() {
        let ok = |t: &str| archive_parts(t, AT).map_err(str::to_owned);
        assert_eq!(ok(A), Ok(vec!["archive".to_owned(), "2026".to_owned()]));
        assert_eq!(ok("{tasks}/old/{yyyy}/{mm}/"), Ok(vec!["old".to_owned(), "2026".to_owned(), "09".to_owned()]));
        for bad in [
            "/x/{yyyy}",
            "{tasks}",
            "{tasks}/",
            "{tasks}//a",
            "{tasks}/../a",
            "{tasks}/{dd}",
            "{tasks}/.a",
            "{tasks}/a/b\\c",
        ] {
            assert!(archive_parts(bad, AT).is_err(), "{bad}");
        }
        assert!(archive_parts(A, "nope").is_err());
    }

    #[test]
    fn a_path_is_a_direct_child_or_in_the_archive_dir() {
        let s = |p: &str| spot("/r", A, p).map(|x| (x.parent.join("/"), x.name));
        assert_eq!(s("/r/a"), Some((String::new(), "a".to_owned())));
        assert_eq!(s("/r/archive/2026/a"), Some(("archive/2026".to_owned(), "a".to_owned())));
        for bad in ["/o/a", "/r", "/r/a/b", "/r/archive/26/a", "/r/archive/2026/a/b", "/r/archive/2026", "/r/../a"] {
            assert_eq!(s(bad), None, "{bad}");
        }
        assert_eq!(archived_spot("/r", A, "/r/a"), None);
        assert_eq!(archived_spot("/r", "/x/{yyyy}", "/r/archive/2026/a"), None);
    }

    #[test]
    fn the_table_says_move_or_stay_and_why() {
        let f = |enabled, has_path, located, parts_ok| decide(&Facts { enabled, has_path, located, parts_ok });
        assert_eq!(f(false, true, true, true), Verdict::Quiet);
        assert_eq!(f(true, false, true, true), Verdict::Quiet);
        assert!(matches!(f(true, true, false, true), Verdict::Stay(w) if w.contains("not a task folder")));
        assert!(matches!(f(true, true, true, false), Verdict::Stay(w) if w.contains("archive dir")));
        assert_eq!(f(true, true, true, true), Verdict::Go);
    }
}
