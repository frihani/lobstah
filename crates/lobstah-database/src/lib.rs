//! SQLite store and the in-memory store used by tests. Adapters for `TaskStore` in `lobstah-tasks`.

pub mod sqlite;
pub mod store;

pub use sqlite::{SqliteStore, StoreError};
pub use store::MemoryStore;
