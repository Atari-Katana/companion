#![forbid(unsafe_code)]
#![deny(missing_docs)]
//! Personal knowledge library scanner, stability gate, and Engram ingestion pipeline.
//!
//! 1. Responsibility: Discovers `~/library` files safely, guards declined items, and extracts chunks into Engram.
//! 2. Why it exists: Grounds persona answers in user documents without background hash thrashing or re-prompt spam.
//! 3. Architectural boundaries: Service crate; bridges filesystem/PDF extraction to `storage` and `memory`.
//! 4. Dependencies: `dreadnought-{core,storage,memory,progress}`, `lopdf`, `sha2`, `hex`, `chrono`, `thiserror`.
//! 5. Relationships: Triggered by `LibraryScanSubscriber` in `crates/app` and commands from `library_panel.rs`.

pub mod error;
pub mod ingest;
pub mod scanner;
pub mod service;

pub use error::LibraryError;
pub use ingest::chunk_document_text;
pub use service::{LibrarySearchHit, LibraryService};
