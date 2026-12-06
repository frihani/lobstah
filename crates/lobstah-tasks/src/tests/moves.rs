use super::*;
use crate::folder::Exists;

/// A disk that records every call. `move_dir` succeeds.
#[derive(Clone, Default)]
struct FakeDisk {
    calls: Arc<Mutex<Vec<String>>>,
}

impl FakeDisk {
    fn log(&self, call: &str) {
        self.calls.lock().unwrap().push(call.to_owned());
    }

    fn moves(&self) -> usize {
        self.calls.lock().unwrap().iter().filter(|c| c.starts_with("move")).count()
    }
}

impl FolderDisk for FakeDisk {
    fn root_usable(&self, _root: &str) -> bool {
        true
    }

    fn probe(&self, _path: &str) -> Result<Probe, AppError> {
        self.log("probe");
        Ok(Probe::Dir)
    }

    fn read_task_md(&self, _folder: &str) -> Option<String> {
        self.log("read");
        None
    }

    fn make_dir(&self, _path: &str) -> Result<(), AppError> {
        self.log("make_dir");
        Ok(())
    }

    fn write_new(&self, _file: &str, _text: &str) -> Result<(), AppError> {
        self.log("write_new");
        Ok(())
    }

    fn replace(&self, _file: &str, _text: &str) -> Result<(), AppError> {
        self.log("replace");
        Ok(())
    }

    fn move_dir(&self, req: &MoveReq, _verify: &dyn Fn(&str) -> bool) -> Result<(), MoveFail> {
        self.log(&format!("move:{}/{}->{}/{}", req.from.join("/"), req.name, req.to.join("/"), req.to_name));
        Ok(())
    }
}

const FOLDER: &str = "/r/a";
const ARCHIVED_FOLDER: &str = "/r/archive/2030/a";

/// Two tasks, moves on, the first task with a stored path and, when asked, an adopted folder.
fn moving(adopted: bool, path: &str) -> (Mem, FakeDisk, Tasks) {
    let (mem, tmux, disk) = (Mem::default(), FakeTmux::default(), FakeDisk::default());
    let free: Exists = Box::new(|_| Ok(false));
    let plan = FolderPlan::new("/r".to_owned(), "{slug}".to_owned(), free)
        .with_disk(Box::new(disk.clone()), false)
        .with_moves(MoveCfg { archive: true, rename: true }, Box::new(|_| {}));
    let app = two(&mem, &tmux).with_folders(plan);
    let id = row(&mem, 0).id;
    mem.set_task_path(&id, path).unwrap();
    if adopted {
        mem.set_adopted(&id);
    }
    (mem, disk, app)
}

fn stored(mem: &Mem) -> Option<String> {
    let id = row(mem, 0).id;
    mem.paths.lock().unwrap().iter().find(|(t, _)| *t == id).map(|(_, p)| p.clone())
}

#[test]
fn archive_of_an_adopted_task_calls_no_move_and_keeps_the_path() {
    let (mem, disk, app) = moving(true, FOLDER);
    assert!(app.archive_task("000001", Force::No).unwrap().changed);
    assert_eq!((disk.moves(), stored(&mem).as_deref()), (0, Some(FOLDER)));
}

#[test]
fn archive_of_a_task_that_is_not_adopted_moves_it() {
    let (mem, disk, app) = moving(false, FOLDER);
    app.archive_task("000001", Force::No).unwrap();
    assert_eq!((disk.moves(), stored(&mem).as_deref()), (1, Some(ARCHIVED_FOLDER)));
}

#[test]
fn reopen_of_an_adopted_task_calls_no_move_and_keeps_the_path() {
    let (mem, disk, app) = moving(true, ARCHIVED_FOLDER);
    app.archive_task("000001", Force::No).unwrap();
    assert!(app.reopen_task("000001").unwrap().changed);
    assert_eq!((disk.moves(), stored(&mem).as_deref()), (0, Some(ARCHIVED_FOLDER)));
}

#[test]
fn reopen_of_a_task_that_is_not_adopted_moves_it_back() {
    let (mem, disk, app) = moving(false, ARCHIVED_FOLDER);
    app.archive_task("000001", Force::No).unwrap();
    app.reopen_task("000001").unwrap();
    assert_eq!((disk.moves(), stored(&mem).as_deref()), (1, Some(FOLDER)));
}

#[test]
fn rename_of_a_done_adopted_task_calls_no_move_and_keeps_the_path() {
    let (mem, disk, app) = moving(true, FOLDER);
    app.complete_task("000001", Force::No).unwrap();
    app.rename_task("000001", "Brand new title").unwrap();
    assert_eq!((disk.moves(), stored(&mem).as_deref()), (0, Some(FOLDER)));
}

#[test]
fn rename_of_a_done_task_that_is_not_adopted_moves_it() {
    let (mem, disk, app) = moving(false, FOLDER);
    app.complete_task("000001", Force::No).unwrap();
    app.rename_task("000001", "Brand new title").unwrap();
    assert_eq!(disk.moves(), 1);
    assert_ne!(stored(&mem).as_deref(), Some(FOLDER));
}

#[test]
fn a_store_that_cannot_answer_counts_as_adopted() {
    let (mem, disk, app) = moving(false, FOLDER);
    mem.fail_is_adopted.store(true, Ordering::SeqCst);
    app.archive_task("000001", Force::No).unwrap();
    assert_eq!((disk.moves(), stored(&mem).as_deref()), (0, Some(FOLDER)));
}

#[test]
fn keep_makes_no_second_folder_for_an_open_task_whose_folder_is_in_the_archive() {
    let (mem, disk, app) = moving(false, ARCHIVED_FOLDER);
    assert!(matches!(app.keep_task("000001"), Err(AppError::InvalidInput(m)) if m.contains("still in the archive")));
    let made = |c: &String| c == "make_dir" || c == "write_new";
    assert!(!disk.calls.lock().unwrap().iter().any(made));
    assert_eq!(stored(&mem).as_deref(), Some(ARCHIVED_FOLDER));
}
