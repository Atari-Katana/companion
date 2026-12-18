#![forbid(unsafe_code)]
#![deny(missing_docs)]
//! Rig agent orchestration, permissioned subsystem tools, and visible execution telemetry.
//!
//! 1. Responsibility: Wraps `rig-agent` and `rig-core` over `DreadnoughtClient` with bounded tool calls.
//! 2. Why it exists: Provides verifiable multi-turn tool execution over Memory, Library, and Calendar services.
//! 3. Architectural boundaries: Service orchestration crate; depends on `companion-{core,engine,storage,memory,library,calendar}`.
//! 4. Dependencies: `rig-agent`, `rig-core`, `reqwest`, `http`, `schemars`, `tokio`, `tokio-util`, `thiserror`.
//! 5. Relationships: Called by `crates/app` when tool-enabled turns run, persisted via `ToolRepository`.

pub mod dreadnought_model;
pub mod error;
pub mod hook;
pub mod runner;
pub mod tools;

pub use dreadnought_model::{DreadnoughtHttpTransport, build_dreadnought_model};
pub use error::AgentError;
pub use hook::{TelemetryPermissionHook, sanitize_args_json, sanitize_output_text};
pub use runner::{
    AgentDefinition, AgentExecutionService, AgentRunResult, AgentServices, default_allowed_tools,
    to_rig_history, to_rig_history_from_prompt,
};
