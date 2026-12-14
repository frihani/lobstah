//! The Go `starred_at` of each task. Go writes RFC 3339 with nanoseconds in UTC; Rust stores whole seconds ending in `Z`.

use lobstah_core::ids::TaskId;
use lobstah_tasks::TaskRecord;

use crate::time::normalize;

/// The star rows to write and one warning per value that does not parse (that star takes the task's `updated_at`).
pub fn carry(tasks: &[TaskRecord], found: &[(String, String)]) -> (Vec<(TaskId, String)>, Vec<String>) {
    let mut rows = Vec::new(); // no-mut: built by the loop
    let mut warnings = Vec::new(); // no-mut: built by the loop
    for task in tasks {
        let Some((_, raw)) = found.iter().find(|(id, _)| id == task.id.as_str()) else { continue };
        match normalize(raw) {
            Some(at) => rows.push((task.id.clone(), at)),
            None => {
                warnings.push(format!(
                    "warning: task {} has a starred_at that does not parse ({raw}); kept the star",
                    task.id
                ));
                rows.push((task.id.clone(), task.updated_at.clone()));
            }
        }
    }
    (rows, warnings)
}
