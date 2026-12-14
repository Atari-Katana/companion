//! Typed errors for persona management and atomic switching.
//!
//! 1. Responsibility: Defines `PersonaError` for storage, emotion, memory, and safeguard failures.
//! 2. Why it exists: Preserves actionable diagnostics when persona CRUD or switching fails.
//! 3. Architectural boundaries: Service error module.
//! 4. Dependencies: `thiserror`, `dreadnought-{core,emotion,memory,storage}`.
//! 5. Relationships: Returned by `PersonaManager` methods.

use dreadnought_core::PersonaId;
use thiserror::Error;

/// Typed errors returned by `dreadnought-persona`.
#[derive(Debug, Error)]
pub enum PersonaError {
    /// Persona ID does not exist.
    #[error("persona {0} not found")]
    NotFound(PersonaId),

    /// SQLite storage error.
    #[error("persona storage error: {0}")]
    Storage(#[from] dreadnought_storage::StorageError),

    /// Emotion engine snapshot/restore error.
    #[error("emotion state error: {0}")]
    Emotion(#[from] dreadnought_emotion::EmotionError),

    /// Engram memory purge error.
    #[error("persona memory error: {0}")]
    Memory(#[from] dreadnought_memory::MemoryServiceError),
}
