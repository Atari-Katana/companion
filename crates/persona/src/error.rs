//! Typed errors for persona management and atomic switching.
//!
//! 1. Responsibility: Defines `PersonaError` for storage, emotion, memory, and safeguard failures.
//! 2. Why it exists: Preserves actionable diagnostics when persona CRUD or switching fails.
//! 3. Architectural boundaries: Service error module.
//! 4. Dependencies: `thiserror`, `companion-{core,emotion,memory,storage}`.
//! 5. Relationships: Returned by `PersonaManager` methods.

use companion_core::PersonaId;
use thiserror::Error;

/// Typed errors returned by `companion-persona`.
#[derive(Debug, Error)]
pub enum PersonaError {
    /// Persona ID does not exist.
    #[error("persona {0} not found")]
    NotFound(PersonaId),

    /// SQLite storage error.
    #[error("persona storage error: {0}")]
    Storage(#[from] companion_storage::StorageError),

    /// Emotion engine snapshot/restore error.
    #[error("emotion state error: {0}")]
    Emotion(#[from] companion_emotion::EmotionError),

    /// Engram memory purge error.
    #[error("persona memory error: {0}")]
    Memory(#[from] companion_memory::MemoryServiceError),
}
