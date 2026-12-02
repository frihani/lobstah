//! Random ids.

#[cfg(test)]
use lobstah_core::ids::TaskId;
use lobstah_tasks::IdSource;

/// Makes UUID v4 values from the operating system's random source.
#[derive(Clone, Copy, Debug, Default)]
pub struct UuidSource;

impl IdSource for UuidSource {
    fn uuid_bytes(&self) -> [u8; 16] {
        uuid::Uuid::new_v4().into_bytes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_36_characters_v4_and_different() {
        let (a, b) = (
            TaskId::from_bytes(UuidSource.uuid_bytes()).to_string(),
            TaskId::from_bytes(UuidSource.uuid_bytes()).to_string(),
        );
        assert_eq!(a.len(), 36);
        assert_eq!(a.as_bytes()[14], b'4');
        assert_ne!(a, b);
    }
}
