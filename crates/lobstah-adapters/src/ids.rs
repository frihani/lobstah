//! Random ids.

use lobstah_app::IdSource;

/// Makes UUID v4 values from the operating system's random source.
#[derive(Clone, Copy, Debug, Default)]
pub struct UuidSource;

impl IdSource for UuidSource {
    fn uuid(&self) -> String {
        uuid::Uuid::new_v4().to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_36_characters_v4_and_different() {
        let (a, b) = (UuidSource.uuid(), UuidSource.uuid());
        assert_eq!(a.len(), 36);
        assert_eq!(a.as_bytes()[14], b'4');
        assert_ne!(a, b);
    }
}
