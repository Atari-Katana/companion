//! Core error types for domain and configuration operations.
//!
//! 1. Responsibility: Defines typed `CoreError` variants using `thiserror`.
//! 2. Why it exists: Avoids opaque string errors in configuration, parsing, and event handling.
//! 3. Architectural boundaries: Domain Core error module; independent of transport and UI.
//! 4. Dependencies: `thiserror`, `std::io`, `toml`.
//! 5. Relationships: Returned by `crates/core` config loaders and wrapped by upper-layer errors.

use std::path::PathBuf;

use thiserror::Error;

/// Typed errors emitted by `dreadnought-core`.
#[derive(Debug, Error)]
pub enum CoreError {
    /// Failed to read or write a configuration or data path.
    #[error("I/O failure at {path}: {source}")]
    Io {
        /// Filesystem path associated with the failure.
        path: PathBuf,
        /// Underlying OS I/O error.
        #[source]
        source: std::io::Error,
    },

    /// Failed to deserialize TOML configuration.
    #[error("invalid TOML configuration at {path}: {source}")]
    TomlDeserialize {
        /// Path of the TOML file.
        path: PathBuf,
        /// Parser error details.
        #[source]
        source: toml::de::Error,
    },

    /// Failed to serialize TOML configuration.
    #[error("failed to serialize TOML configuration: {0}")]
    TomlSerialize(#[from] toml::ser::Error),

    /// Configuration semantic validation failed.
    #[error("invalid configuration value: {0}")]
    InvalidConfig(String),
}
