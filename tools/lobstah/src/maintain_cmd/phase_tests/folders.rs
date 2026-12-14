use std::fs::{self, File};
use std::path::Path;
use std::time::{Duration, UNIX_EPOCH};

use crate::maintain_cmd::folder_scan::{first_date, first_word, scan_head};
use crate::maintain_cmd::folders_phase::folders;
use crate::testdir::TestDir;
use crate::timefmt;

const DAY: i64 = 86_400;
const THREE_WEEKS: i64 = 21 * DAY;

fn midnight(date: &str) -> i64 {
    timefmt::epoch_secs(&format!("{date}T00:00:00")).unwrap()
}

/// The clock of the tests: 2026-08-01 00:00 UTC.
fn now() -> i64 {
    midnight("2026-08-01")
}

fn put(root: &Path, folder: &str, file: &str, text: &str) {
    fs::create_dir_all(root.join(folder)).unwrap();
    fs::write(root.join(folder).join(file), text).unwrap();
}

fn lines(text: &str) -> Vec<String> {
    text.split('\n').map(str::to_owned).collect()
}

fn titles(root: &Path) -> Vec<String> {
    let got = folders(Some(root), now(), THREE_WEEKS, 0).unwrap();
    got.findings.into_iter().map(|f| f.title).collect()
}

#[test]
fn done_living_hidden_and_archive_folders_are_not_scanned() {
    let dir = TestDir::new();
    for name in ["done_a", "living_b", ".hidden", "archive", "plain"] {
        put(&dir.0, name, "task.md", "Status: open\nUpdated: 2026-01-01\n");
    }
    put(&dir.0, "archived", "task.md", "Status: open\nUpdated: 2026-01-01\n");
    fs::write(dir.0.join("a-file.md"), "Status: open\nUpdated: 2026-01-01\n").unwrap();
    assert_eq!(titles(&dir.0), ["archived", "plain"]);
    let got = folders(Some(&dir.0), now(), THREE_WEEKS, 0).unwrap();
    assert_eq!(got.summary, "2 of 2 open folders idle longer than 3 weeks");
}

#[test]
fn the_status_line_matches_with_floating_asterisks_and_any_case_at_column_zero_only() {
    for (line, status) in [
        ("Status: open", "open"),
        ("**Status**: Blocked on review", "blocked"),
        ("**Status:** draft", "draft"),
        ("* Status : open", ""),
        ("STATUS:   **Done**", "done"),
        ("status: \u{23f3} draft, awaiting approval", "draft"),
        ("  Status: open", ""),
        ("Statuses: open", ""),
        ("Status:", ""),
        ("Status: ---", ""),
    ] {
        let got = scan_head(&lines(line), 0);
        assert_eq!(got.status, status, "{line:?}");
    }
}

#[test]
fn only_the_first_twenty_lines_count_and_the_first_status_with_a_word_wins() {
    let late = format!("{}Status: open", "x\n".repeat(20));
    assert_eq!(scan_head(&lines(&late), 0).status, "");
    let inside = format!("{}Status: open", "x\n".repeat(19));
    assert_eq!(scan_head(&lines(&inside), 0).status, "open");
    assert_eq!(scan_head(&lines("Status: ---\nStatus: cut"), 0).status, "cut");
    assert_eq!(scan_head(&lines("Status: open\nStatus: done"), 0).status, "open");
}

#[test]
fn the_date_comes_from_the_status_line_first_then_the_updated_line() {
    let off = 0;
    let both = scan_head(&lines("Status: open - Updated 2026-03-03\nUpdated: 2026-02-02"), off);
    assert_eq!(both.updated, Some(midnight("2026-03-03")));
    // As in Go, the first date found wins, so an earlier Updated line beats the status line.
    let early = scan_head(&lines("Updated: 2026-02-02\nStatus: open - Updated 2026-03-03"), off);
    assert_eq!(early.updated, Some(midnight("2026-02-02")));
    let updated = scan_head(&lines("Status: open\n**Updated**: on 2026-02-02 by me"), off);
    assert_eq!(updated.updated, Some(midnight("2026-02-02")));
    assert_eq!(scan_head(&lines("Status: open\nUpdated: soon"), off).updated, None);
    assert_eq!(first_date("x 2026-13-01 2026-01-01", off), None);
    assert_eq!(first_date("2026-02-29", off), None);
    assert_eq!(first_date("2028-02-29", off), Some(midnight("2028-02-29")));
    assert_eq!(first_date("2026-07-02", 3600), Some(midnight("2026-07-02") - 3600));
    assert_eq!(first_word("\u{2705} Done-ish_2 rest"), "done-ish_2");
}

#[test]
fn a_cut_folder_is_scanned_but_never_reported_and_the_summary_counts_it() {
    let dir = TestDir::new();
    put(&dir.0, "gone", "task.md", "Status: cut\nUpdated: 2026-01-01\n");
    put(&dir.0, "finished", "task.md", "Status: done\nUpdated: 2026-01-01\n");
    put(&dir.0, "live", "task.md", "Status: living\nUpdated: 2026-01-01\n");
    let got = folders(Some(&dir.0), now(), THREE_WEEKS, 0).unwrap();
    assert!(got.findings.is_empty());
    assert_eq!(got.summary, "no open folder of 3 has been idle longer than 3 weeks");
}

#[test]
fn a_stale_folder_gives_a_finding_with_status_age_and_path_and_findings_sort_by_title() {
    let dir = TestDir::new();
    put(&dir.0, "b-late", "task.md", "Status: blocked\nUpdated: 2026-06-01\n");
    put(&dir.0, "a-early", "task.md", "Status: open - 2026-05-01\n");
    put(&dir.0, "c-fresh", "task.md", "Status: open\nUpdated: 2026-07-30\n");
    let got = folders(Some(&dir.0), now(), THREE_WEEKS, 0).unwrap();
    assert_eq!(got.summary, "2 of 3 open folders idle longer than 3 weeks");
    let [a, b] = got.findings.as_slice() else { panic!("{:?}", got.findings) };
    assert_eq!((a.title.as_str(), a.detail.as_str()), ("a-early", "open, last updated 13 weeks"));
    assert_eq!((b.title.as_str(), b.detail.as_str()), ("b-late", "blocked, last updated 8 weeks"));
    assert_eq!(a.path, dir.0.join("a-early").to_string_lossy());
    assert_eq!((a.short_id.as_str(), a.starred), ("", false));
}

#[test]
fn one_folder_is_a_singular_and_a_folder_idle_exactly_at_the_cutoff_counts() {
    let dir = TestDir::new();
    put(&dir.0, "edge", "task.md", "Status: open\nUpdated: 2026-07-11\n");
    let got = folders(Some(&dir.0), now(), THREE_WEEKS, 0).unwrap();
    assert_eq!(got.summary, "1 of 1 open folder idle longer than 3 weeks");
    put(&dir.0, "edge", "task.md", "Status: open\nUpdated: 2026-07-12\n");
    assert!(folders(Some(&dir.0), now(), THREE_WEEKS, 0).unwrap().findings.is_empty());
}

#[test]
fn with_no_date_the_newest_markdown_time_stands_in() {
    let dir = TestDir::new();
    put(&dir.0, "undated", "task.md", "Status: open\n");
    put(&dir.0, "undated", "notes.md", "nothing\n");
    let old = UNIX_EPOCH + Duration::from_secs(u64::try_from(midnight("2026-05-01")).unwrap());
    let newer = UNIX_EPOCH + Duration::from_secs(u64::try_from(midnight("2026-07-30")).unwrap());
    File::options().write(true).open(dir.0.join("undated/task.md")).unwrap().set_modified(old).unwrap();
    File::options().write(true).open(dir.0.join("undated/notes.md")).unwrap().set_modified(old).unwrap();
    let got = folders(Some(&dir.0), now(), THREE_WEEKS, 0).unwrap();
    assert_eq!(got.findings.len(), 1);
    assert_eq!(got.findings[0].detail, "open, last updated 13 weeks");
    File::options().write(true).open(dir.0.join("undated/notes.md")).unwrap().set_modified(newer).unwrap();
    assert!(folders(Some(&dir.0), now(), THREE_WEEKS, 0).unwrap().findings.is_empty());
}

#[test]
fn a_folder_with_no_markdown_or_no_status_is_ignored_and_the_first_sorted_document_with_a_status_wins() {
    let dir = TestDir::new();
    put(&dir.0, "empty", "readme.txt", "Status: open\n");
    put(&dir.0, "nostatus", "task.md", "just text\n");
    put(&dir.0, "two", "a.md", "no status here\n");
    put(&dir.0, "two", "b.md", "Status: done\nUpdated: 2026-01-01\n");
    put(&dir.0, "two", "c.md", "Status: open\nUpdated: 2026-01-01\n");
    let got = folders(Some(&dir.0), now(), THREE_WEEKS, 0).unwrap();
    assert!(got.findings.is_empty());
    assert_eq!(got.summary, "no open folder of 1 has been idle longer than 3 weeks");
}

#[test]
fn an_unset_or_missing_root_is_skipped_with_the_exact_summary() {
    for root in [None, Some(Path::new(""))] {
        let got = folders(root, now(), THREE_WEEKS, 0).unwrap();
        assert_eq!((got.skipped, got.summary.as_str()), (true, "no task directory configured"));
    }
    let dir = TestDir::new();
    let got = folders(Some(&dir.0.join("not-yet")), now(), THREE_WEEKS, 0).unwrap();
    assert_eq!((got.skipped, got.summary.as_str()), (true, "the task directory does not exist yet"));
    fs::write(dir.0.join("file"), "x").unwrap();
    assert!(folders(Some(&dir.0.join("file")), now(), THREE_WEEKS, 0).is_err());
}

#[test]
fn the_phase_writes_nothing_and_leaves_every_time_alone() {
    let dir = TestDir::new();
    put(&dir.0, "a", "task.md", "Status: open\nUpdated: 2026-01-01\n");
    let listing = |p: &Path| -> Vec<(String, u64, std::time::SystemTime)> {
        let mut all: Vec<_> = fs::read_dir(p) // no-mut: sorted below
            .unwrap()
            .chain(fs::read_dir(p.join("a")).unwrap())
            .map(|e| {
                let m = e.as_ref().unwrap().metadata().unwrap();
                (e.unwrap().path().to_string_lossy().into_owned(), m.len(), m.modified().unwrap())
            })
            .collect();
        all.sort(); // no-mut: sort in place
        all
    };
    let before = listing(&dir.0);
    folders(Some(&dir.0), now(), THREE_WEEKS, 0).unwrap();
    assert_eq!(listing(&dir.0), before);
}

#[test]
fn a_symlinked_document_and_a_fifo_named_md_are_not_read() {
    let outside = TestDir::new();
    fs::write(outside.0.join("secret.md"), "Status: open\nUpdated: 2026-01-01\n").unwrap();
    let dir = TestDir::new();
    fs::create_dir_all(dir.0.join("linked")).unwrap();
    std::os::unix::fs::symlink(outside.0.join("secret.md"), dir.0.join("linked/x.md")).unwrap();
    fs::create_dir_all(dir.0.join("piped")).unwrap();
    // mkfifoat is missing on macOS and a socket path can pass its length limit there.
    #[cfg(target_os = "linux")]
    rustix::fs::mkfifoat(rustix::fs::CWD, dir.0.join("piped/x.md"), rustix::fs::Mode::RUSR | rustix::fs::Mode::WUSR)
        .unwrap();
    fs::create_dir_all(dir.0.join("dired/x.md")).unwrap();
    let got = folders(Some(&dir.0), now(), THREE_WEEKS, 0).unwrap();
    assert!(got.findings.is_empty());
    assert_eq!(got.summary, "no open folder of 0 has been idle longer than 3 weeks");
}
