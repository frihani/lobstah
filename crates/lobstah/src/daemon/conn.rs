//! One daemon connection. It is counted from accept and leaves an idle wait when the daemon stops.

use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use super::drain::Inflight;
use lobstah_rpc::{self as rpc, ErrorCode, FrameError, Response};

/// How long an idle wait blocks before it checks the stop flag.
const IDLE_POLL: Duration = Duration::from_millis(100);
/// The read and write limit once a frame has started.
const FRAME_LIMIT: Duration = Duration::from_secs(5);

#[derive(Clone, Copy)]
pub(super) struct Limits {
    pub(super) idle: Duration,
    pub(super) frame: Duration,
}

impl Limits {
    pub(super) const DEFAULT: Self = Self { idle: IDLE_POLL, frame: FRAME_LIMIT };
}

/// Reads the stream, and fails with `TimedOut` once `until` has passed. No `until` means no deadline.
struct Bounded<'a> {
    stream: &'a UnixStream,
    until: Option<Instant>,
}

impl Read for Bounded<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.until.is_some_and(|u| Instant::now() >= u) {
            return Err(io::Error::new(io::ErrorKind::TimedOut, "the connection deadline passed"));
        }
        Read::read(&mut &*self.stream, buf)
    }
}

enum Idle {
    Ready,
    Closed,
    Stopped,
}

/// Blocks in the read timeout until a byte is buffered, the peer closes, or the daemon stops.
fn wait_for_byte(reader: &mut BufReader<Bounded<'_>>, stop: &AtomicBool) -> io::Result<Idle> {
    loop {
        match reader.fill_buf() {
            Ok([]) => return Ok(Idle::Closed),
            Ok(_) => return Ok(Idle::Ready),
            Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) => {
                if stop.load(Ordering::Relaxed) {
                    return Ok(Idle::Stopped);
                }
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
}

/// macOS fails a timeout call with `InvalidInput` once the peer closed. That is safe to skip: a read then
/// returns the buffered bytes and end of input without blocking, and a write fails at once.
fn timeout_or_closed(result: io::Result<()>) -> io::Result<()> {
    match result {
        Err(e) if e.kind() == io::ErrorKind::InvalidInput => Ok(()),
        other => other,
    }
}

/// Answers requests on one connection until the peer closes, a frame fails, or the daemon stops while idle.
///
/// A frame that has started is read to its end, then answered. A partial frame is never handled.
pub(super) fn serve_connection(
    stream: &UnixStream,
    stop: &AtomicBool,
    limits: Limits,
    // no-mut: the handler may keep state between requests
    mut handler: impl FnMut(&[u8]) -> Vec<u8>,
) -> io::Result<()> {
    stream.set_nonblocking(false)?;
    timeout_or_closed(stream.set_write_timeout(Some(limits.frame)))?;
    let mut reader = BufReader::new(Bounded { stream, until: None }); // no-mut: the buffer keeps bytes between requests
    loop {
        reader.get_mut().until = None;
        timeout_or_closed(stream.set_read_timeout(Some(limits.idle)))?;
        match wait_for_byte(&mut reader, stop)? {
            Idle::Ready => {}
            Idle::Closed | Idle::Stopped => return Ok(()),
        }
        reader.get_mut().until = Some(Instant::now() + rpc::CONNECTION_DEADLINE);
        timeout_or_closed(stream.set_read_timeout(Some(limits.frame)))?;
        let reply = match rpc::read_frame(&mut reader) {
            Ok(frame) => handler(&frame),
            Err(FrameError::Empty) => return Ok(()),
            Err(FrameError::TooLarge) => {
                Response::fail("", ErrorCode::MessageTooLarge, "message is larger than 1 MiB").encode()
            }
            Err(FrameError::Io(e)) => return Err(e),
        };
        (&*stream).write_all(&reply)?;
    }
}

/// Counts the connection from accept, then serves it on its own thread. `done` runs after the stream closes.
pub(super) fn spawn_counted(
    inflight: &Inflight,
    stream: UnixStream,
    stop: &Arc<AtomicBool>,
    limits: Limits,
    handler: impl FnMut(&[u8]) -> Vec<u8> + Send + 'static,
    done: impl FnOnce() + Send + 'static,
) {
    let guard = inflight.enter();
    let stop = Arc::clone(stop);
    std::thread::spawn(move || {
        let _ = serve_connection(&stream, &stop, limits, handler);
        drop(stream);
        done();
        drop(guard);
    });
}

#[cfg(test)]
mod tests;
