use super::*;
use std::sync::mpsc;
use std::time::Instant;

const SHORT: Duration = Duration::from_millis(150);

#[test]
fn no_request_returns_at_once() {
    let started = Instant::now();
    assert!(Inflight::default().wait(Duration::from_secs(5)));
    assert!(started.elapsed() < SHORT);
}

#[test]
fn waits_for_a_request_in_flight() {
    let inflight = Inflight::default();
    let (release, latch) = mpsc::channel::<()>();
    let (reply, delivered) = mpsc::channel::<&str>();
    let worker = inflight.clone();
    let handle = std::thread::spawn(move || {
        let _guard = worker.enter();
        let _ = latch.recv();
        let _ = reply.send("done");
    });
    while inflight.active() == 0 {
        std::thread::yield_now();
    }
    let releaser = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(50));
        let _ = release.send(());
    });
    assert!(inflight.wait(Duration::from_secs(5)), "the wait must end when the request ends");
    assert_eq!(delivered.try_recv().ok(), Some("done"), "the reply is delivered before the wait ends");
    let _ = handle.join();
    let _ = releaser.join();
}

#[test]
fn abandons_a_request_that_never_ends() {
    let inflight = Inflight::default();
    let _stuck = inflight.enter();
    let started = Instant::now();
    assert!(!inflight.wait(Duration::from_millis(100)));
    assert!(started.elapsed() < Duration::from_secs(2));
}

#[test]
fn an_idle_connection_does_not_count() {
    let inflight = Inflight::default();
    let (a, _b) = std::os::unix::net::UnixStream::pair().expect("pair");
    let reader = std::thread::spawn(move || {
        // no-mut: read needs &mut buffer
        let mut buf = [0_u8; 1];
        let _ = std::io::Read::read(&mut &a, &mut buf);
    });
    let started = Instant::now();
    assert!(inflight.wait(Duration::from_secs(5)));
    assert!(started.elapsed() < SHORT);
    drop(_b);
    let _ = reader.join();
}

#[test]
fn a_panic_in_a_handler_releases_the_count() {
    let inflight = Inflight::default();
    let worker = inflight.clone();
    let outcome = std::thread::spawn(move || {
        let _guard = worker.enter();
        panic!("handler failed");
    })
    .join();
    assert!(outcome.is_err());
    assert_eq!(inflight.active(), 0);
    assert!(inflight.wait(SHORT));
}
