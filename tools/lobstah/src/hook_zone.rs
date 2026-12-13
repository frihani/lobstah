//! The local time zone offset, read from a TZif file. Reading is the only effect.
//!
//! A fat file (transitions up to 2037, as Debian and Ubuntu ship) gives the exact offset. A file with no
//! transitions gives its first type. A slim file after its last transition gives the last type, so a DST zone
//! can be one hour off until the rules are read. A missing or bad file means UTC, as in Go.

use std::path::{Path, PathBuf};

/// The default zone file.
pub const LOCALTIME: &str = "/etc/localtime";
const ZONEINFO: &str = "/usr/share/zoneinfo";

/// The file `TZ` names. Unset is the system file, empty is UTC, and a name or absolute path is looked up.
pub fn zone_file(tz: Option<&str>) -> Option<PathBuf> {
    match tz {
        None => Some(PathBuf::from(LOCALTIME)),
        Some("") => None,
        Some(name) => {
            let name = name.strip_prefix(':').unwrap_or(name);
            if name.contains("..") {
                None
            } else if name.starts_with('/') {
                Some(PathBuf::from(name))
            } else {
                Some(Path::new(ZONEINFO).join(name))
            }
        }
    }
}

fn be32(b: &[u8], at: usize) -> Option<usize> {
    let raw: [u8; 4] = b.get(at..at.checked_add(4)?)?.try_into().ok()?;
    usize::try_from(u32::from_be_bytes(raw)).ok()
}

fn be64(b: &[u8], at: usize) -> Option<i64> {
    let raw: [u8; 8] = b.get(at..at.checked_add(8)?)?.try_into().ok()?;
    Some(i64::from_be_bytes(raw))
}

fn bei32(b: &[u8], at: usize) -> Option<i64> {
    let raw: [u8; 4] = b.get(at..at.checked_add(4)?)?.try_into().ok()?;
    Some(i64::from(i32::from_be_bytes(raw)))
}

/// The six counts of a header at `at`: is-ut, is-std, leap, time, type and char counts.
fn counts(b: &[u8], at: usize) -> Option<[usize; 6]> {
    if b.get(at..at + 4)? != b"TZif" {
        return None;
    }
    let n = |i: usize| be32(b, at + 20 + 4 * i);
    Some([n(0)?, n(1)?, n(2)?, n(3)?, n(4)?, n(5)?])
}

/// The offset in seconds east of UTC at `utc_secs`, from the second (64-bit) block of a TZif file.
pub fn offset_in(file: &[u8], utc_secs: i64) -> Option<i64> {
    let [ut, std, leap, times, types, chars] = counts(file, 0)?;
    let v1 = times * 5 + types * 6 + chars + leap * 8 + std + ut;
    let head = 44 + v1;
    let [_, _, _, t2, _, _] = counts(file, head)?;
    let body = head + 44;
    let kinds = body + t2 * 8;
    let count = (0..t2).take_while(|i| be64(file, body + i * 8).is_some_and(|t| t <= utc_secs)).count();
    let kind = if count == 0 { 0 } else { usize::from(*file.get(kinds + count - 1)?) };
    bei32(file, kinds + t2 + kind * 6)
}

/// The offset for `tz`, with `read` giving the bytes of a file. UTC when anything fails.
pub fn offset_at(tz: Option<&str>, read: impl Fn(&Path) -> Option<Vec<u8>>, utc_secs: i64) -> i64 {
    zone_file(tz).and_then(|p| read(&p)).and_then(|bytes| offset_in(&bytes, utc_secs)).unwrap_or(0)
}
