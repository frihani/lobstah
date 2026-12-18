use super::*;
use std::io::BufRead;
use std::sync::atomic::AtomicUsize;
use std::sync::mpsc;

const LIMITS: Limits = Limits { idle: Duration::from_millis(20), frame: Duration::from_millis(150) };

struct Fixture {
    client: UnixStream,
    inflight: Inflight,
    stop: Arc<AtomicBool>,
    handled: Arc<AtomicUsize>,
    ended: mpsc::Receiver<()>,
}

fn start(handler_delay: Duration) -> Fixture {
    let (client, server) = UnixStream::pair().expect("pair");
    let (inflight, stop) = (Inflight::default(), Arc::new(AtomicBool::new(false)));
    let handled = Arc::new(AtomicUsize::new(0));
    let (count, (tell, ended)) = (Arc::clone(&handled), mpsc::channel());
    let handler = move |_: &[u8]| {
        std::thread::sleep(handler_delay);
        count.fetch_add(1, Ordering::SeqCst);
        b"ok\n".to_vec()
    };
    spawn_counted(&inflight, server, &stop, LIMITS, handler, move || {
        let _ = tell.send(());
    });
    Fixture { client, inflight, stop, handled, ended }
}

fn reply_of(client: &UnixStream) -> String {
    // macOS rejects the timeout once the server side closed; the read still ends.
    let _ = client.set_read_timeout(Some(Duration::from_secs(2)));
    let mut line = String::new(); // no-mut: read_line appends into it
    let _ = BufReader::new(client).read_line(&mut line);
    line
}

#[test]
fn a_frame_sent_just_before_stop_is_answered_before_the_wait_ends() {
    let f = start(Duration::from_millis(100));
    assert_eq!(f.inflight.active(), 1, "counted from accept");
    (&f.client).write_all(b"{\"a\":1}\n").expect("send");
    f.stop.store(true, Ordering::SeqCst);
    assert!(f.inflight.wait(Duration::from_secs(2)));
    assert_eq!(f.handled.load(Ordering::SeqCst), 1, "the handler finished before the wait ended");
    assert_eq!(reply_of(&f.client), "ok\n");
}

#[test]
fn a_half_sent_frame_at_stop_is_never_handled() {
    let f = start(Duration::ZERO);
    (&f.client).write_all(b"{\"a\":").expect("send");
    f.stop.store(true, Ordering::SeqCst);
    let started = Instant::now();
    assert!(f.inflight.wait(Duration::from_secs(2)));
    assert!(started.elapsed() < Duration::from_millis(500));
    assert_eq!(f.handled.load(Ordering::SeqCst), 0);
    assert!(f.ended.recv_timeout(Duration::from_secs(1)).is_ok());
}

#[test]
fn two_requests_on_one_connection_both_get_replies() {
    let f = start(Duration::ZERO);
    // no-mut: read_line needs a mutable reader
    let mut reader = BufReader::new(&f.client);
    // macOS rejects the timeout once the server side closed; the read still ends.
    let _ = f.client.set_read_timeout(Some(Duration::from_secs(2)));
    for _ in 0..2 {
        (&f.client).write_all(b"{}\n").expect("send");
        let mut line = String::new(); // no-mut: read_line appends into it
        reader.read_line(&mut line).expect("reply");
        assert_eq!(line, "ok\n");
    }
    assert_eq!(f.handled.load(Ordering::SeqCst), 2);
    f.stop.store(true, Ordering::SeqCst);
    assert!(f.inflight.wait(Duration::from_secs(2)));
}

#[test]
fn a_frame_sent_by_a_client_that_already_closed_is_still_handled() {
    let (client, server) = UnixStream::pair().expect("pair");
    (&client).write_all(b"{\"a\":1}\n").expect("send");
    drop(client);
    let (inflight, stop) = (Inflight::default(), Arc::new(AtomicBool::new(false)));
    let handled = Arc::new(AtomicUsize::new(0));
    let (count, (tell, ended)) = (Arc::clone(&handled), mpsc::channel());
    let handler = move |_: &[u8]| {
        count.fetch_add(1, Ordering::SeqCst);
        b"ok\n".to_vec()
    };
    spawn_counted(&inflight, server, &stop, LIMITS, handler, move || {
        let _ = tell.send(());
    });
    assert!(ended.recv_timeout(Duration::from_secs(2)).is_ok(), "the connection thread ended");
    assert_eq!(handled.load(Ordering::SeqCst), 1);
}

#[test]
fn timeout_or_closed_skips_invalid_input_only() {
    let invalid = Err(io::Error::from(io::ErrorKind::InvalidInput));
    assert!(timeout_or_closed(invalid).is_ok());
    let denied = Err(io::Error::from(io::ErrorKind::PermissionDenied));
    assert_eq!(timeout_or_closed(denied).map_err(|e| e.kind()), Err(io::ErrorKind::PermissionDenied));
    assert!(timeout_or_closed(Ok(())).is_ok());
}
