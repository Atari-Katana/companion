//! Conversational stage, editorial message cards, and floating keyboard composer.
//!
//! 1. Responsibility: Organizes the primary chat view, stage chrome, message renderer, and composer.
//! 2. Why it exists: Decomposes complex GPUI view logic into <=500-line cohesive modules.
//! 3. Architectural boundaries: UI chat module; emits `UiCommand` and consumes `UiEvent`.
//! 4. Dependencies: `gpui`, `companion-core`, `crate::{bridge,layout,markdown,primitives,theme,typography}`.
//! 5. Relationships: Mounted as root view of the primary GPUI window in `crates/app`.

mod accessors;
pub mod composer;
pub mod message_view;
pub mod stage;
mod state;
mod stream_state;
pub mod view;

pub use view::ChatWorkspaceView;
