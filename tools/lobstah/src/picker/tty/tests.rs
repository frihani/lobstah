use super::*;
use std::collections::VecDeque;

#[derive(Default)]
struct Fake {
    written: Vec<u8>,
    raw: bool,
    restored: u32,
    fail_enter: bool,
    input: VecDeque<u8>,
}

impl Tty for Fake {
    fn read(&mut self, buf: &mut [u8], _wait: Option<Duration>) -> io::Result<usize> {
        let n = buf.len().min(self.input.len());
        for slot in buf.iter_mut().take(n) {
            *slot = self.input.pop_front().unwrap_or(0);
        }
        Ok(n)
    }
    fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.written.extend_from_slice(bytes);
        Ok(())
    }
    fn size(&self) -> (u16, u16) {
        DEFAULT_SIZE
    }
    fn resized(&mut self) -> bool {
        false
    }
    fn enter_raw(&mut self) -> io::Result<()> {
        if self.fail_enter {
            return Err(io::Error::other("no raw"));
        }
        self.raw = true;
        Ok(())
    }
    fn discard_input(&mut self) {
        self.input.clear();
    }
    fn restore(&mut self) -> io::Result<()> {
        self.raw = false;
        self.restored += 1;
        Ok(())
    }
}

fn restored_text(f: &Fake) -> bool {
    f.written.ends_with(RESTORE.as_bytes()) && f.restored == 1 && !f.raw
}

#[test]
fn the_guard_restores_on_a_normal_return() {
    // no-mut: the fake records what the code under test does
    let mut f = Fake::default();
    {
        // no-mut: the fake records what the code under test does
        let mut g = enter_raw(&mut f).unwrap();
        assert!(g.raw);
        g.write(b"draw\r\n").unwrap();
    }
    assert!(restored_text(&f), "{:?}", f.written);
    assert!(f.written.starts_with(b"draw\r\n"));
}

#[test]
fn the_guard_restores_on_an_error_path() {
    fn work(f: &mut Fake) -> Result<(), String> {
        let _g = enter_raw(f).map_err(|e| e.to_string())?;
        Err("pick failed".to_owned())
    }
    // no-mut: the fake records what the code under test does
    let mut f = Fake::default();
    assert!(work(&mut f).is_err());
    assert!(restored_text(&f));
}

#[test]
fn the_guard_restores_on_a_panic() {
    // no-mut: the fake records what the code under test does
    let mut f = Fake::default();
    let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _g = enter_raw(&mut f).unwrap();
        panic!("boom");
    }));
    assert!(caught.is_err());
    assert!(restored_text(&f));
}

#[test]
fn a_failed_raw_mode_gives_no_guard_and_no_restore_write() {
    // no-mut: the fake records what the code under test does
    let mut f = Fake { fail_enter: true, ..Fake::default() };
    assert!(enter_raw(&mut f).is_err());
    assert!(f.written.is_empty() && f.restored == 0);
}

#[test]
fn the_restore_text_shows_the_cursor_and_leaves_the_alternate_screen() {
    assert_eq!(RESTORE, "\x1b[?25h\x1b[?1049l");
}

#[test]
fn the_size_falls_back_to_80_by_24() {
    for (got, want) in [
        (None, (80, 24)),
        (Some((0, 24)), (80, 24)),
        (Some((100, 0)), (80, 24)),
        (Some((0, 0)), (80, 24)),
        (Some((120, 40)), (120, 40)),
        (Some((1, 1)), (1, 1)),
    ] {
        assert_eq!(size_or_default(got), want, "{got:?}");
    }
}

#[test]
fn the_escape_reader_never_reads_a_split_arrow_as_esc() {
    use Escape::*;
    for (bytes, timed_out, want) in [
        (&[27u8][..], false, Incomplete),
        (&[27], true, Esc),
        (&[27, b'['], false, Incomplete),
        (&[27, b'['], true, Unknown(2)),
        (&[27, b'[', b'A'], false, Up),
        (&[27, b'[', b'B'], false, Down),
        (&[27, b'[', b'A'], true, Up),
        (&[27, b'[', b'C'], false, Esc),
        (&[27, b'x'], false, Esc),
        (&b"q"[..], false, Unknown(1)),
        (&[], false, Unknown(1)),
    ] {
        assert_eq!(escape(bytes, timed_out), want, "{bytes:?} {timed_out}");
    }
    assert_eq!(ESCAPE_WAIT, Duration::from_millis(50));
}

#[test]
fn a_fake_terminal_replays_an_arrow_in_two_reads() {
    // no-mut: the fake records what the code under test does
    let mut f = Fake { input: VecDeque::from(vec![27, b'[', b'A']), ..Fake::default() };
    // no-mut: the fake records what the code under test does
    let mut one = [0u8; 1];
    // no-mut: the fake records what the code under test does
    let mut got = Vec::new();
    assert_eq!(f.read(&mut one, None).unwrap(), 1);
    got.push(one[0]);
    assert_eq!(escape(&got, false), Escape::Incomplete);
    // no-mut: the fake records what the code under test does
    let mut rest = [0u8; 2];
    let n = f.read(&mut rest, Some(ESCAPE_WAIT)).unwrap();
    got.extend_from_slice(&rest[..n]);
    assert_eq!(escape(&got, false), Escape::Up);
}

// Linux only: a macOS pty master is not a terminal until its slave opens, and rustix has no pty feature here.
#[cfg(target_os = "linux")]
#[test]
fn raw_flags_clear_echo_icanon_isig_and_opost_and_set_vmin_vtime() {
    use rustix::termios::{InputModes, OutputModes};
    // A pty master gives a real settings value without touching this terminal.
    let master = std::fs::OpenOptions::new().read(true).write(true).open("/dev/ptmx").unwrap();
    let old = tcgetattr(&master).unwrap();
    let raw = raw_flags(&old);
    assert!(!raw.local_modes.intersects(LocalModes::ECHO | LocalModes::ICANON | LocalModes::ISIG));
    assert!(!raw.output_modes.contains(OutputModes::OPOST));
    assert!(!raw.input_modes.contains(InputModes::ICRNL));
    assert_eq!((raw.special_codes[SpecialCodeIndex::VMIN], raw.special_codes[SpecialCodeIndex::VTIME]), (1, 0));
    let poll = polling(&raw);
    assert_eq!((poll.special_codes[SpecialCodeIndex::VMIN], poll.special_codes[SpecialCodeIndex::VTIME]), (0, 1));
    assert!(!poll.local_modes.intersects(LocalModes::ECHO | LocalModes::ICANON | LocalModes::ISIG));
}

#[test]
fn a_resize_signal_sets_the_latch_once() {
    let latch = Latch::on(&[SIGWINCH]).unwrap();
    assert!(!latch.take());
    signal_hook::low_level::raise(SIGWINCH).unwrap();
    assert!(latch.take());
    assert!(!latch.take());
}

#[test]
fn sigint_sigterm_and_sighup_end_a_picker() {
    assert_eq!(STOP_SIGNALS, [SIGINT, SIGTERM, SIGHUP]);
}

#[test]
fn the_guard_discards_queued_input_before_it_restores() {
    // no-mut: the fake records what the code under test does
    let mut f = Fake { input: VecDeque::from(*b"yy"), ..Fake::default() };
    drop(enter_raw(&mut f).unwrap());
    assert!(f.input.is_empty() && f.restored == 1);
}

#[test]
fn a_run_of_fast_zero_reads_is_the_end_of_input_and_a_timeout_is_not() {
    // no-mut: the run counts the reads
    let mut run = EofRun::default();
    let fast = Duration::from_millis(1);
    assert!((0..EOF_RUN - 1).all(|_| !run.zero(fast)));
    assert!(run.zero(fast));
    // no-mut: the run counts the reads
    let mut slow = EofRun::default();
    assert!((0..50).all(|_| !slow.zero(Duration::from_millis(100))));
    assert!((0..EOF_RUN - 1).all(|_| !slow.zero(fast)));
    assert!(!{ slow.zero(Duration::from_millis(100)) });
    assert!((0..EOF_RUN - 1).all(|_| !slow.zero(fast)));
}

#[test]
fn the_latch_names_the_signal_that_came() {
    let latch = Latch {
        flags: vec![(SIGINT, Arc::new(AtomicBool::new(false))), (SIGHUP, Arc::new(AtomicBool::new(true)))],
        ids: Vec::new(),
    };
    assert_eq!(latch.which(), Some(SIGHUP));
    assert!(latch.peek() && latch.take() && !latch.peek() && latch.which().is_none());
}
