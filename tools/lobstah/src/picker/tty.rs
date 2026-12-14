//! The terminal layer (SPEC B9): raw mode, size and restore behind a small trait.
//! In raw mode `OPOST` is off, so every line ends with `\r\n`. A guard restores the terminal on drop.

use std::io;
use std::ops::{Deref, DerefMut};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use rustix::termios::{
    LocalModes, OptionalActions, QueueSelector, SpecialCodeIndex, Termios, isatty, tcflush, tcgetattr, tcgetwinsize,
    tcsetattr,
};
use signal_hook::SigId;
use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM, SIGWINCH};

/// How long a lone Esc waits for the rest of an arrow sequence (decision 3).
pub const ESCAPE_WAIT: Duration = Duration::from_millis(50);
/// Shows the cursor and leaves the alternate screen. The guard writes it on drop.
pub const RESTORE: &str = "\x1b[?25h\x1b[?1049l";
/// The size used when the terminal gives none (columns, rows).
pub const DEFAULT_SIZE: (u16, u16) = (80, 24);
/// The signals that end a picker. `ISIG` is off, so Ctrl-C is a byte and not one of these.
pub const STOP_SIGNALS: [i32; 3] = [SIGINT, SIGTERM, SIGHUP];

/// A terminal. Tests use a fake, so no test touches the real terminal.
pub trait Tty {
    /// Reads up to `buf.len()` bytes. `Ok(0)` means the wait ended with no input (`wait` is `Some`),
    /// the input ended, or a stop signal arrived. With `wait` `None` it blocks until one of these, or until a resize
    /// makes it fail with `Interrupted` (the caller reads `resized` and reads again).
    ///
    /// # Errors
    ///
    /// Fails when the terminal cannot be read.
    fn read(&mut self, buf: &mut [u8], wait: Option<Duration>) -> io::Result<usize>;
    /// Writes all of `bytes` in one call and flushes.
    ///
    /// # Errors
    ///
    /// Fails when the terminal cannot be written.
    fn write(&mut self, bytes: &[u8]) -> io::Result<()>;
    /// The size as (columns, rows). Read it on every draw. Zero or an error gives 80x24.
    fn size(&self) -> (u16, u16);
    /// True once after a resize (`SIGWINCH`). The flag clears when read.
    fn resized(&mut self) -> bool;
    /// Saves the terminal settings and switches to raw mode.
    ///
    /// # Errors
    ///
    /// Fails when the settings cannot be read or written. Nothing changed then.
    fn enter_raw(&mut self) -> io::Result<()>;
    /// Writes the saved settings back. Does nothing when raw mode is off.
    ///
    /// # Errors
    ///
    /// Fails when the settings cannot be written.
    fn restore(&mut self) -> io::Result<()>;
    /// Drops the input that is queued and unread. It keeps a key typed before a question from answering it.
    fn discard_input(&mut self);
}

/// Raw mode on a [`Tty`]. Drop writes [`RESTORE`] and restores the settings: on a return, on an error and on a panic.
pub struct RawGuard<'a, T: Tty> {
    tty: &'a mut T,
}

/// Enters raw mode and returns the guard. Use the guard as the terminal.
///
/// # Errors
///
/// Fails when raw mode cannot be entered.
pub fn enter_raw<T: Tty>(tty: &mut T) -> io::Result<RawGuard<'_, T>> {
    tty.enter_raw()?;
    Ok(RawGuard { tty })
}

impl<T: Tty> Deref for RawGuard<'_, T> {
    type Target = T;
    fn deref(&self) -> &T {
        self.tty
    }
}

impl<T: Tty> DerefMut for RawGuard<'_, T> {
    fn deref_mut(&mut self) -> &mut T {
        self.tty
    }
}

impl<T: Tty> Drop for RawGuard<'_, T> {
    fn drop(&mut self) {
        let _ = self.tty.write(RESTORE.as_bytes());
        self.tty.discard_input();
        let _ = self.tty.restore();
    }
}

/// The size to use: the terminal's when both sides are above zero, else 80x24.
#[must_use]
pub fn size_or_default(got: Option<(u16, u16)>) -> (u16, u16) {
    got.filter(|&(cols, rows)| cols > 0 && rows > 0).unwrap_or(DEFAULT_SIZE)
}

/// The raw mode settings made from `old`: `ECHO`, `ICANON` and `ISIG` off, `VMIN` 1, `VTIME` 0, and `OPOST` off.
#[must_use]
pub fn raw_flags(old: &Termios) -> Termios {
    // no-mut: make_raw and the flag edits change the copy in place
    let mut t = old.clone();
    t.make_raw();
    t.local_modes.remove(LocalModes::ECHO | LocalModes::ICANON | LocalModes::ISIG);
    t.special_codes[SpecialCodeIndex::VMIN] = 1;
    t.special_codes[SpecialCodeIndex::VTIME] = 0;
    t
}

/// `raw` with a read that returns after 0.1 s without input (`VMIN` 0, `VTIME` 1). The unit of `VTIME` is 0.1 s.
#[must_use]
pub fn polling(raw: &Termios) -> Termios {
    // no-mut: the two codes are set on the copy
    let mut t = raw.clone();
    t.special_codes[SpecialCodeIndex::VMIN] = 0;
    t.special_codes[SpecialCodeIndex::VTIME] = 1;
    t
}

/// What the bytes after a first Esc mean.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Escape {
    /// The bytes are the start of a longer sequence. Read again, for at most [`ESCAPE_WAIT`].
    Incomplete,
    /// A lone Esc.
    Esc,
    Up,
    Down,
    /// Not a key the pickers know. The count is how many bytes to drop.
    Unknown(usize),
}

/// Reads bytes that start with Esc. `timed_out` is true when the wait for more bytes ended with none.
/// A split `ESC [ A` is `Incomplete` until it is whole, so it is never read as a lone Esc.
#[must_use]
pub fn escape(bytes: &[u8], timed_out: bool) -> Escape {
    match bytes {
        [0x1b, b'[', b'A', ..] => Escape::Up,
        [0x1b, b'[', b'B', ..] => Escape::Down,
        [0x1b] if timed_out => Escape::Esc,
        [0x1b] | [0x1b, b'['] if !timed_out => Escape::Incomplete,
        [0x1b, b'['] => Escape::Unknown(2),
        [0x1b, ..] => Escape::Esc,
        _ => Escape::Unknown(1),
    }
}

/// A flag for each signal that the signal sets. `take` reads and clears them.
pub struct Latch {
    flags: Vec<(i32, Arc<AtomicBool>)>,
    ids: Vec<SigId>,
}

impl Latch {
    /// Sets a flag on each of `signals`.
    ///
    /// # Errors
    ///
    /// Fails when a handler cannot be set.
    pub fn on(signals: &[i32]) -> io::Result<Self> {
        // no-mut: one flag and one handler are added for each signal
        let (mut flags, mut ids) = (Vec::new(), Vec::new());
        for &signal in signals {
            let flag = Arc::new(AtomicBool::new(false));
            ids.push(signal_hook::flag::register(signal, Arc::clone(&flag))?);
            flags.push((signal, flag));
        }
        Ok(Self { flags, ids })
    }

    /// True when a signal came since the last call.
    #[must_use]
    pub fn take(&self) -> bool {
        self.flags.iter().fold(false, |hit, (_, flag)| flag.swap(false, Ordering::Relaxed) || hit)
    }

    /// True when a signal came. The flags stay set.
    #[must_use]
    pub fn peek(&self) -> bool {
        self.which().is_some()
    }

    /// The first signal that came, if any. The flags stay set.
    #[must_use]
    pub fn which(&self) -> Option<i32> {
        self.flags.iter().find(|(_, flag)| flag.load(Ordering::Relaxed)).map(|(signal, _)| *signal)
    }
}

impl Drop for Latch {
    fn drop(&mut self) {
        for id in &self.ids {
            signal_hook::low_level::unregister(*id);
        }
    }
}

/// Zero reads that come back at once are the end of input: a timeout takes 0.1 s.
const EOF_FAST: Duration = Duration::from_millis(20);
const EOF_RUN: u32 = 5;

/// Counts the zero reads in a row that came back at once.
#[derive(Default)]
pub struct EofRun(u32);

impl EofRun {
    /// Records a zero read that took `took`. True once the run is long enough to be the end of input.
    pub fn zero(&mut self, took: Duration) -> bool {
        self.0 = if took < EOF_FAST { self.0.saturating_add(1) } else { 0 };
        self.0 >= EOF_RUN
    }
}

/// While true, a stop signal ends the process the default way. Off only while a picker holds the terminal.
fn end_on_signal() -> &'static AtomicBool {
    static FLAG: OnceLock<Arc<AtomicBool>> = OnceLock::new();
    FLAG.get_or_init(|| {
        let flag = Arc::new(AtomicBool::new(true));
        for signal in STOP_SIGNALS {
            let _ = signal_hook::flag::register_conditional_default(signal, Arc::clone(&flag));
        }
        flag
    })
}

/// The process terminal: stdin and stdout.
pub struct StdTty {
    saved: Option<Termios>,
    stop: Option<Latch>,
    winch: Option<Latch>,
}

impl StdTty {
    /// The terminal when stdin and stdout are both terminals, else `None`: the caller falls back to the line selector.
    #[must_use]
    pub fn open() -> Option<Self> {
        (isatty(std::io::stdin()) && isatty(std::io::stdout())).then_some(Self { saved: None, stop: None, winch: None })
    }
}

impl Tty for StdTty {
    fn read(&mut self, buf: &mut [u8], wait: Option<Duration>) -> io::Result<usize> {
        // no-mut: counts the zero reads that return at once
        let mut eof = EofRun::default();
        loop {
            if self.stop.as_ref().is_some_and(Latch::peek) {
                return Ok(0);
            }
            if wait.is_none() && self.winch.as_ref().is_some_and(Latch::peek) {
                return Err(io::ErrorKind::Interrupted.into());
            }
            let started = Instant::now();
            match rustix::io::read(std::io::stdin(), &mut *buf) {
                Ok(0) if wait.is_none() && self.saved.is_some() => {
                    if eof.zero(started.elapsed()) {
                        return Ok(0);
                    }
                }
                Ok(n) => return Ok(n),
                Err(rustix::io::Errno::INTR) if wait.is_none() => {}
                Err(rustix::io::Errno::INTR) => return Ok(0),
                Err(e) => return Err(e.into()),
            }
        }
    }

    fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
        // no-mut: tracks the bytes still to write
        let mut rest = bytes;
        while !rest.is_empty() {
            match rustix::io::write(std::io::stdout(), rest) {
                Ok(n) => rest = &rest[n..],
                Err(rustix::io::Errno::INTR) => {}
                Err(e) => return Err(e.into()),
            }
        }
        Ok(())
    }

    fn size(&self) -> (u16, u16) {
        size_or_default(tcgetwinsize(std::io::stdout()).ok().map(|w| (w.ws_col, w.ws_row)))
    }

    fn resized(&mut self) -> bool {
        self.winch.as_ref().is_some_and(Latch::take)
    }

    fn enter_raw(&mut self) -> io::Result<()> {
        if self.saved.is_some() {
            return Ok(());
        }
        let old = tcgetattr(std::io::stdin())?;
        let end = end_on_signal();
        let (stop, winch) = (Latch::on(&STOP_SIGNALS)?, Latch::on(&[SIGWINCH])?);
        tcsetattr(std::io::stdin(), OptionalActions::Now, &polling(&raw_flags(&old)))?;
        end.store(false, Ordering::Relaxed);
        (self.saved, self.stop, self.winch) = (Some(old), Some(stop), Some(winch));
        Ok(())
    }

    fn restore(&mut self) -> io::Result<()> {
        let Some(old) = self.saved.take() else { return Ok(()) };
        let hit = self.stop.as_ref().and_then(Latch::which);
        self.stop = None;
        self.winch = None;
        let done = tcsetattr(std::io::stdin(), OptionalActions::Flush, &old);
        end_on_signal().store(true, Ordering::Relaxed);
        if let Some(signal) = hit {
            // The picker ended on this signal: end the process the default way, now the terminal is back.
            let _ = signal_hook::low_level::emulate_default_handler(signal);
        }
        Ok(done?)
    }

    fn discard_input(&mut self) {
        let _ = tcflush(std::io::stdin(), QueueSelector::IFlush);
    }
}

impl Drop for StdTty {
    fn drop(&mut self) {
        let _ = self.restore();
    }
}

#[cfg(test)]
mod tests;
