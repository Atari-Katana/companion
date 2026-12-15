#![forbid(unsafe_code)]
#![deny(missing_docs)]
//! Hardware-accelerated GPUI desktop user interface for Companion.
//!
//! 1. Responsibility: Renders chat streams, separated reasoning, Markdown, progress windows, and diagnostics.
//! 2. Why it exists: Keeps all GPUI rendering and interaction logic isolated from Tokio background I/O.
//! 3. Architectural boundaries: UI layer; communicates with Tokio runtime strictly via `UiBridge` channels.
//! 4. Dependencies: `gpui`, `pulldown-cmark`, `ttf-parser`, `tokio::sync`, `companion-{core,heartbeat,progress}`.
//! 5. Relationships: Launched by `crates/app` and tested via `#[gpui::test]` in `tests/ui_tests.rs`.

pub mod beacons;
pub mod bridge;
pub mod calendar;
pub mod chat;
pub mod diagnostics;
pub mod layout;
pub mod library_panel;
pub mod markdown;
pub mod persona_panel;
pub mod primitives;
pub mod progress_window;
pub mod text_edit;
pub mod text_input;
pub mod theme;
pub mod tool_cards;
pub mod typography;
pub mod verify_panel;

pub use bridge::{UiBridge, UiCommand, UiEvent};
pub use chat::ChatWorkspaceView;
pub use layout::InspectorPane;
pub use progress_window::ProgressWindowView;
pub use theme::ThemeMode;
pub use typography::FontManager;
