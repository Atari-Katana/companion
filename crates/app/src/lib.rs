#![forbid(unsafe_code)]
#![deny(missing_docs)]
//! Application bootstrap library exposing the Tokio runtime orchestrator and GPUI launcher.
//!
//! 1. Responsibility: Exposes `AppRuntime` and GPUI desktop launcher for `Companion`.
//! 2. Why it exists: Allows both the binary entrypoint and E2E integration tests to drive the full stack.
//! 3. Architectural boundaries: Application composition root; wires Infrastructure, Services, and UI.
//! 4. Dependencies: All Phase 1 workspace crates plus `gpui`, `gpui_platform`, `tokio`, `tracing`.
//! 5. Relationships: Used by `src/main.rs` and `tests/e2e_lifecycle.rs`.

mod agent_runner;
mod commands;
mod commands_calendar;
mod commands_conv;
mod commands_signals;
mod emotion_appraisal;
pub mod gui;
pub mod runtime;
mod runtime_init;
mod settings_store;
pub mod subscribers;
pub mod tts;
mod turn_coordinator;
mod turn_lifecycle;
mod turn_perf;
mod turn_probe;
mod turn_runner;
mod turn_stream;
mod verify_runner;

pub use runtime::AppRuntime;
