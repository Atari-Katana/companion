//! Submodules implementing Rig [`rig_core::tool::Tool`] adapters over subsystem services.
//!
//! 1. Responsibility: Organizes Memory, Library, Calendar/Tasks/Routines, and (Phase 6) Beacon tools.
//! 2. Why it exists: Keeps each domain tool adapter focused and under the 500-line file limit.
//! 3. Architectural boundaries: Service layer adapters; never access SQLite directly.
//! 4. Dependencies: `dreadnought-{memory,library,calendar}`, `rig-core`, `schemars`, `serde`.
//! 5. Relationships: Registered by `crates/agents/src/runner.rs`.

pub mod beacons;
pub mod calendar;
pub mod library;
pub mod memory;
pub mod tasks;
