//! Conversational workspace views, message cards, and keyboard-driven composer.
//!
//! 1. Responsibility: Organizes the primary chat view, message renderer, and input composer.
//! 2. Why it exists: Decomposes complex GPUI view logic into <=500-line cohesive modules.
//! 3. Architectural boundaries: UI chat module; emits `UiCommand` and consumes `UiEvent`.
//! 4. Dependencies: `gpui`, `dreadnought-core`, `crate::{bridge,diagnostics,markdown,theme,typography}`.
//! 5. Relationships: Mounted as root view of the primary GPUI window in `crates/app`.

pub mod chrome;
pub mod composer;
pub mod message_view;
mod panels;
mod state;
pub mod view;

pub use view::ChatWorkspaceView;
