//! Four-region Solstice Atelier spatial layout (`activity_rail`, `inspector`, `status_footer`).
//!
//! 1. Responsibility: Defines `InspectorPane` and renders the rail, studio inspector, and footer.
//! 2. Why it exists: Enforces a calm editorial workbench without stacked top panels or side crowding.
//! 3. Architectural boundaries: Layout shell within `crates/ui`; delegates sub-panel contents cleanly.
//! 4. Dependencies: `gpui`, `chrono`, `companion-{core,emotion,heartbeat}`, `crate::{beacons,calendar,chat,diagnostics,library_panel,persona_panel,primitives,theme,typography}`.
//! 5. Relationships: Mounted by `ChatWorkspaceView::render` in `crates/ui/src/chat/view.rs`.

pub mod activity_rail;
pub mod inspector;
pub mod status_footer;
mod threads_pane;

pub use activity_rail::{ActivityRailCallbacks, ActivityRailProps, render_activity_rail};
pub use status_footer::{StatusFooterProps, render_status_footer};

/// Single-slot right-hand Inspector Studio pane identifiers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InspectorPane {
    /// Conversation thread switcher and creation drawer.
    Threads,
    /// Attention Beacons queue and Rules/Quiet-Hours settings.
    Beacons,
    /// Calendar Day/Week/Agenda, Tasks, and Routines workbench.
    Schedule,
    /// `~/library` personal knowledge files and ingestion queue.
    Library,
    /// Persona switcher, voice metadata, and PAD Emotion/Memory inspector.
    Personas,
    /// Heartbeat, typography, and GPU diagnostics inspector.
    Diagnostics,
}

impl InspectorPane {
    /// Ordered sequence of navigation panes rendered along the vertical Activity Rail.
    pub const ALL: [Self; 6] = [
        Self::Threads,
        Self::Beacons,
        Self::Schedule,
        Self::Library,
        Self::Personas,
        Self::Diagnostics,
    ];

    /// Human-readable title displayed in the right-hand Inspector Studio header.
    #[must_use]
    pub const fn title(self) -> &'static str {
        match self {
            Self::Threads => "Threads",
            Self::Beacons => "Attention Beacons",
            Self::Schedule => "Calendar & Tasks",
            Self::Library => "Personal Library",
            Self::Personas => "Personas & Emotion",
            Self::Diagnostics => "System & Telemetry",
        }
    }

    /// Two-letter monospace monogram rendered inside the Activity Rail button.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::Threads => "TH",
            Self::Beacons => "BC",
            Self::Schedule => "SC",
            Self::Library => "LB",
            Self::Personas => "PS",
            Self::Diagnostics => "SY",
        }
    }

    /// Short caption rendered beneath the monogram inside the Activity Rail button.
    #[must_use]
    pub const fn short_label(self) -> &'static str {
        match self {
            Self::Threads => "Threads",
            Self::Beacons => "Beacons",
            Self::Schedule => "Plan",
            Self::Library => "Library",
            Self::Personas => "Persona",
            Self::Diagnostics => "System",
        }
    }
}
