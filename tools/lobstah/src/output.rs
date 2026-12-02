//! The one place that writes terminal text. Callers pass a `Write` handle.

use std::io::{self, Write};

/// Writes `text` and a newline to `out`.
///
/// # Errors
///
/// Fails when the handle cannot be written, such as a closed pipe.
pub fn line(out: &mut impl Write, text: &str) -> io::Result<()> {
    writeln!(out, "{text}")
}

/// Writes `text` to `out` as given, with no added newline.
///
/// # Errors
///
/// Fails when the handle cannot be written, such as a closed pipe.
pub fn text(out: &mut impl Write, text: &str) -> io::Result<()> {
    out.write_all(text.as_bytes())
}

/// A write target for tests that needs no `mut` binding.
#[cfg(test)]
pub(crate) mod sink {
    use std::cell::RefCell;
    use std::io::{self, Write};

    #[derive(Default)]
    pub struct Sink(RefCell<Vec<u8>>);

    impl Sink {
        pub fn text(&self) -> String {
            String::from_utf8_lossy(&self.0.borrow()).into_owned()
        }
    }

    impl Write for &Sink {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.0.borrow_mut().extend_from_slice(buf);
            Ok(buf.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sink::Sink;

    #[test]
    fn writes_text_and_newline() {
        let sink = Sink::default();
        line(&mut &sink, "hello").unwrap();
        assert_eq!(sink.text(), "hello\n");
    }

    #[test]
    fn text_adds_no_newline() {
        let sink = Sink::default();
        text(&mut &sink, "a").unwrap();
        assert_eq!(sink.text(), "a");
    }
}
