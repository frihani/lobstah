//! Fixtures for the picker tests.

use super::state::Item;

pub const NOW: i64 = 100_000;

/// An open task with a runtime and an age in seconds.
pub fn item(title: &str, short: &str, runtime: &str, alive: bool, age_secs: i64) -> Item {
    Item {
        id: format!("id-{short}"),
        short_id: short.to_owned(),
        title: title.to_owned(),
        slug: title.to_lowercase().replace(' ', "-"),
        lifecycle: "open".to_owned(),
        turn: "IDLE".to_owned(),
        runtime: runtime.to_owned(),
        tmux_alive: alive,
        attached: 0,
        updated_at: format!("2026-01-01T00:{:02}:00Z", 59_i64.saturating_sub(age_secs / 60).max(0)),
        activity: NOW - age_secs,
    }
}

/// Two tasks: one live, one with a gone session.
pub fn two() -> Vec<Item> {
    vec![
        item("AcmeCo callback query guard", "a1b2c3", "LIVE", true, 30),
        item("Orchard merge", "g7h8i9", "LIVE", false, 3700),
    ]
}

/// `n` open tasks, `Task 01`, `Task 02`, and so on, each one minute older.
pub fn many(n: usize) -> Vec<Item> {
    (1..=n)
        .map(|i| {
            item(&format!("Task {i:02}"), &format!("s{i:05}"), "PAUSED", false, i64::try_from(i).unwrap_or(0) * 60)
        })
        .collect()
}

/// One scripted event of the fake terminal.
pub enum Ev {
    /// Bytes the user types after the next screen. `discard_input` does not drop them.
    Bytes(&'static [u8]),
    /// Bytes already in the input queue. `discard_input` and a restore drop them.
    Queued(&'static [u8]),
    /// A stop signal: `read` gives `Ok(0)`.
    Stop,
    /// A resize: the size changes and `read` is interrupted.
    Resize,
    Fail,
}

/// A terminal that replays `Ev` and records every write. An empty script reads `Ok(0)`.
pub struct Fake {
    pub script: std::collections::VecDeque<Ev>,
    pub writes: Vec<Vec<u8>>,
    pub restored: u32,
    pub discarded: u32,
    pub fail_enter: bool,
    pub size: (u16, u16),
    pub resize_flag: bool,
}

impl Fake {
    pub fn new(script: Vec<Ev>) -> Self {
        Self {
            script: script.into(),
            writes: Vec::new(),
            restored: 0,
            discarded: 0,
            fail_enter: false,
            size: (80, 24),
            resize_flag: false,
        }
    }

    /// Every write joined as text.
    pub fn text(&self) -> String {
        self.writes.iter().map(|w| String::from_utf8_lossy(w).into_owned()).collect()
    }
}

impl super::tty::Tty for Fake {
    fn read(&mut self, buf: &mut [u8], _wait: Option<std::time::Duration>) -> std::io::Result<usize> {
        match self.script.pop_front() {
            Some(Ev::Bytes(b) | Ev::Queued(b)) => {
                let n = b.len().min(buf.len());
                buf.iter_mut().zip(b).for_each(|(slot, byte)| *slot = *byte);
                Ok(n)
            }
            Some(Ev::Resize) => {
                self.size = (100, 30);
                self.resize_flag = true;
                Err(std::io::ErrorKind::Interrupted.into())
            }
            Some(Ev::Fail) => Err(std::io::Error::other("read failed")),
            Some(Ev::Stop) | None => Ok(0),
        }
    }
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<()> {
        self.writes.push(bytes.to_vec());
        Ok(())
    }
    fn size(&self) -> (u16, u16) {
        self.size
    }
    fn resized(&mut self) -> bool {
        std::mem::take(&mut self.resize_flag)
    }
    fn enter_raw(&mut self) -> std::io::Result<()> {
        if self.fail_enter { Err(std::io::Error::other("no raw")) } else { Ok(()) }
    }
    fn restore(&mut self) -> std::io::Result<()> {
        self.restored += 1;
        Ok(())
    }
    fn discard_input(&mut self) {
        self.discarded += 1;
        while matches!(self.script.front(), Some(Ev::Queued(_))) {
            self.script.pop_front();
        }
    }
}
