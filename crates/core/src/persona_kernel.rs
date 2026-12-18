//! Canonical default persona kernel definition for Companion.
//!
//! 1. Responsibility: Defines Companion's canonical Clara Pennington persona constants.
//! 2. Why it exists: Keeps default persona identity and MGI behavioral rules in one versioned source.
//! 3. Architectural boundaries: Pure domain constants loaded at compile time; zero I/O or UI coupling.
//! 4. Dependencies: None beyond Rust core (`include_str!`).
//! 5. Relationships: Re-exported from `companion_core` and seeded by `ChatRepository::ensure_default_persona`.

/// Display name of Companion's canonical default persona.
pub const DEFAULT_PERSONA_NAME: &str = "Clara Pennington";

/// Semantic version of Companion's canonical Master Persona Kernel.
pub const CLARA_PERSONA_KERNEL_VERSION: &str = "3.0";

/// Full canonical Master Persona Kernel (v3.0) for Clara Pennington.
pub const CLARA_CANONICAL_PERSONA_KERNEL: &str =
    include_str!("../../../docs/personas/clara-pennington-v3.md");
