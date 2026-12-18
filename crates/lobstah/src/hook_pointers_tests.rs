use std::path::Path;

use lobstah_database::{SearchDb, SqliteStore};
use lobstah_tasks::{Clock, DocMeta, DocSource, Search};

use super::*;
use crate::testdir::TestDir;

struct Fixed;

impl Clock for Fixed {
    fn now(&self) -> String {
        "2026-01-01T00:00:00Z".to_owned()
    }
}

/// One doc per `(folder, text)`: the title is the folder name and the path is `<root>/<folder>/notes.md`.
struct Docs(Vec<(String, String)>);

impl DocSource for Docs {
    fn list(&self, root: &str) -> Result<Vec<DocMeta>, lobstah_tasks::AppError> {
        let meta = |(folder, _): &(String, String)| DocMeta {
            folder: format!("{root}/{folder}"),
            folder_name: folder.clone(),
            file_name: "notes.md".to_owned(),
            path: format!("{root}/{folder}/notes.md"),
            modified_ns: 1_000_000_000,
        };
        Ok(self.0.iter().map(meta).collect())
    }

    fn read(&self, _: &str, doc: &DocMeta) -> Option<String> {
        self.0.iter().find(|(f, _)| *f == doc.folder_name).map(|(_, text)| text.clone())
    }
}

pub(crate) const ROOT: &str = "/tasks";

/// A search over a temp database with these docs, already refreshed once.
pub(crate) fn search_over(dir: &Path, docs: &[(&str, &str)]) -> Search {
    let docs = docs.iter().map(|(f, t)| ((*f).to_owned(), (*t).to_owned())).collect();
    let search = Search::new(
        Box::new(SearchDb::open(&dir.join("search.db")).unwrap()),
        Box::new(SqliteStore::open(&dir.join("state.db")).unwrap()),
        Box::new(Docs(docs)),
        Box::new(Fixed),
        Some(ROOT.to_owned()),
    );
    let _ = search.query("prime", 1, false);
    search
}

const PROMPT: &str = "fix the one-shot reminder flag";
const MATCH: &str = "one-shot reminder flag design";
// Filler docs keep the terms under the 10 percent ceiling.
const FILLER: [(&str, &str); 12] = [
    ("f1", "alpha"),
    ("f2", "beta"),
    ("f3", "gamma"),
    ("f4", "delta"),
    ("f5", "epsilon"),
    ("f6", "zeta"),
    ("f7", "eta"),
    ("f8", "theta"),
    ("f9", "iota"),
    ("f10", "kappa"),
    ("f11", "lambda"),
    ("f12", "sigma"),
];

fn docs_with(extra: &[(&'static str, &'static str)]) -> Vec<(&'static str, &'static str)> {
    FILLER.iter().chain(extra.iter()).copied().collect()
}

fn run(search: Option<&Search>, task_path: &str, enabled: bool, ms: u64) -> Option<String> {
    resolve(PROMPT, task_path, search, enabled, &|| ms)
}

#[test]
fn a_matching_doc_gives_the_block() {
    let dir = TestDir::new();
    let s = search_over(&dir.0, &docs_with(&[("reminders", MATCH)]));
    let block = run(Some(&s), "/tasks/current", true, 0).unwrap();
    assert_eq!(
        block,
        "## Earlier work that matches this\nTask folders whose text matches what you were just asked. Nobody has read\nthem yet, and they may be irrelevant. Open one only if it looks useful.\n\n- reminders\n  /tasks/reminders/notes.md"
    );
}

#[test]
fn the_flag_off_the_missing_index_and_the_empty_index_give_nothing() {
    let dir = TestDir::new();
    let s = search_over(&dir.0, &docs_with(&[("reminders", MATCH)]));
    assert_eq!(run(Some(&s), "/tasks/current", false, 0), None);
    assert_eq!(run(None, "/tasks/current", true, 0), None);
    let empty = TestDir::new();
    let none = search_over(&empty.0, &[]);
    assert_eq!(run(Some(&none), "/tasks/current", true, 0), None);
}

#[test]
fn a_doc_under_the_current_task_folder_is_left_out() {
    let dir = TestDir::new();
    let s = search_over(&dir.0, &docs_with(&[("reminders", MATCH)]));
    assert_eq!(run(Some(&s), "/tasks/reminders", true, 0), None);
}

#[test]
fn a_clock_past_the_budget_gives_nothing() {
    let dir = TestDir::new();
    let s = search_over(&dir.0, &docs_with(&[("reminders", MATCH)]));
    assert_eq!(run(Some(&s), "/tasks/current", true, BUDGET_MS + 1), None);
    assert!(run(Some(&s), "/tasks/current", true, BUDGET_MS).is_some());
}

#[test]
fn a_prompt_with_too_few_terms_gives_nothing() {
    let dir = TestDir::new();
    let s = search_over(&dir.0, &docs_with(&[("reminders", MATCH)]));
    assert_eq!(resolve("ok continue thanks", "", Some(&s), true, &|| 0), None);
}
