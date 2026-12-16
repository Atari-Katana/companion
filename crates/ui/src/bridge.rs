//! Non-blocking channel bridge between GPUI main thread and Tokio background runtime.
//!
//! 1. Responsibility: Defines `UiCommand`, `UiEvent`, and `UiBridge` channel endpoints.
//! 2. Why it exists: Ensures zero blocking I/O on the GPUI render/event thread.
//! 3. Architectural boundaries: UI boundary contract; carries domain DTOs across thread pools.
//! 4. Dependencies: `tokio::sync`, `companion-core`, `companion-heartbeat`, `companion-progress`.
//! 5. Relationships: Created in `crates/app` runtime and consumed by `ChatWorkspaceView`.

use companion_core::{
    Beacon, BeaconId, BeaconRule, CalendarEvent, ConversationId, ConversationRecord,
    EngineHealthState, EventId, EventStatus, LibraryFileId, LibraryFileRecord, MessageId,
    MessageRecord, OperationId, PersonaId, PersonaRecord, QuietHoursConfig, RoutineId,
    RoutineRecord, RoutineTargetKind, TaskId, TaskPriority, TaskRecord, TaskStatus,
    ToolExecutionRecord, TurnId, TypographyConfig, VerificationReport, VerifyStage,
};
use companion_emotion::EmotionInspectorState;
use companion_heartbeat::HeartbeatDiagnostics;
use companion_progress::ProgressSnapshot;
use tokio::sync::{mpsc, watch};

/// Commands sent from the GPUI UI thread to the background Tokio runtime.
#[derive(Debug, Clone)]
pub enum UiCommand {
    /// Submit a new user prompt in `conversation_id`.
    SendMessage {
        /// Target conversation.
        conversation_id: ConversationId,
        /// User prompt text.
        text: String,
    },
    /// Abort the currently streaming assistant turn.
    CancelGeneration {
        /// Target conversation.
        conversation_id: ConversationId,
    },
    /// Create and select a new conversation.
    NewConversation,
    /// Load messages for an existing conversation.
    SelectConversation {
        /// Selected conversation.
        conversation_id: ConversationId,
    },
    /// Rename an existing conversation owned by the active persona.
    RenameConversation {
        /// Target conversation.
        conversation_id: ConversationId,
        /// New title.
        title: String,
    },
    /// Delete a conversation owned by the active persona.
    DeleteConversation {
        /// Target conversation.
        conversation_id: ConversationId,
    },
    /// Request cancellation of a long-running tracked operation.
    CancelOperation {
        /// Operation to cancel.
        operation_id: OperationId,
    },
    /// Dismiss a surfaced operation error banner.
    DismissProgressError {
        /// Failed operation ID.
        operation_id: OperationId,
    },
    /// Request an immediate Dreadnought health & model refresh.
    RefreshEngine,
    /// Atomically switch active persona.
    SwitchPersona {
        /// Target persona ID.
        persona_id: PersonaId,
    },
    /// Create a new persona profile.
    CreatePersona {
        /// Display name.
        name: String,
        /// System prompt.
        system_prompt: String,
        /// Voice provider metadata label.
        voice_provider: String,
        /// Voice ID metadata label.
        voice_id: String,
    },
    /// Update an existing persona profile (including voice metadata & prompt).
    UpdatePersona(PersonaRecord),
    /// Safeguarded delete of a persona profile.
    DeletePersona {
        /// Persona ID to remove.
        persona_id: PersonaId,
    },
    /// Enable or disable Chain of Verification for upcoming user turns.
    SetVerificationEnabled(bool),
    /// Trigger an immediate `~/library` metadata/stability scan.
    ScanLibraryNow,
    /// Ingest a discovered/deferred (or explicitly overridden declined) library file.
    IngestLibraryFile {
        /// File record ID.
        file_id: LibraryFileId,
        /// Explicit user override when re-ingesting a declined file.
        allow_declined: bool,
    },
    /// Defer prompting for `file_id` for 24 hours.
    DeferLibraryFile {
        /// File record ID.
        file_id: LibraryFileId,
    },
    /// Permanently decline `file_id` so it is never re-prompted or auto-ingested.
    DeclineLibraryFile {
        /// File record ID.
        file_id: LibraryFileId,
    },
    /// Create a calendar event.
    CreateEvent {
        /// Title.
        title: String,
        /// Start timestamp (RFC 3339).
        starts_at_rfc3339: String,
        /// End timestamp (RFC 3339).
        ends_at_rfc3339: String,
        /// IANA timezone.
        timezone: String,
        /// Optional RFC 5545 RRULE.
        rrule: Option<String>,
    },
    /// Update event status (triggers transactional task sync).
    SetEventStatus {
        /// Event ID.
        event_id: EventId,
        /// Target status.
        status: EventStatus,
    },
    /// Delete a calendar event.
    DeleteEvent {
        /// Event ID.
        event_id: EventId,
    },
    /// Create a task.
    CreateTask {
        /// Title.
        title: String,
        /// Priority tier.
        priority: TaskPriority,
        /// Optional due date (RFC 3339).
        due_at_rfc3339: Option<String>,
    },
    /// Update task status (triggers transactional event sync).
    SetTaskStatus {
        /// Task ID.
        task_id: TaskId,
        /// Target status.
        status: TaskStatus,
    },
    /// Delete a task.
    DeleteTask {
        /// Task ID.
        task_id: TaskId,
    },
    /// Create a recurring routine.
    CreateRoutine {
        /// Title.
        title: String,
        /// IANA timezone.
        timezone: String,
        /// RFC 5545 RRULE string.
        rrule: String,
        /// Materialization target kind.
        target_kind: RoutineTargetKind,
    },
    /// Delete a recurring routine and unlink materialized items.
    DeleteRoutine {
        /// Routine ID.
        routine_id: RoutineId,
    },
    /// Activate or pause a recurring routine.
    ToggleRoutineActive {
        /// Routine ID.
        routine_id: RoutineId,
        /// Target active flag.
        active: bool,
    },
    /// Refresh calendar/tasks/routines and trigger immediate catch-up processing.
    RefreshCalendar,
    /// Reload `config.toml` typography and scan user fonts off-thread.
    ReloadTypography,
    /// Enable or disable Rig agent tool calls for subsequent turns.
    SetToolsEnabled(bool),
    /// Acknowledge an active Attention Beacon.
    AcknowledgeBeacon {
        /// Target beacon ID.
        beacon_id: BeaconId,
    },
    /// Snooze an active Attention Beacon until an RFC 3339 timestamp.
    SnoozeBeacon {
        /// Target beacon ID.
        beacon_id: BeaconId,
        /// Target wake timestamp (RFC 3339).
        until_rfc3339: String,
    },
    /// Resolve an open Attention Beacon.
    ResolveBeacon {
        /// Target beacon ID.
        beacon_id: BeaconId,
        /// Optional resolution note.
        note: Option<String>,
    },
    /// Dismiss an open Attention Beacon.
    DismissBeacon {
        /// Target beacon ID.
        beacon_id: BeaconId,
    },
    /// Toggle manual Focus Mode suppression.
    SetFocusMode(bool),
    /// Persist an updated per-kind Attention Beacon rule.
    UpdateBeaconRule(BeaconRule),
    /// Persist updated Quiet Hours / Reduced Motion / Focus settings.
    UpdateQuietHours(QuietHoursConfig),
    /// Request immediate Attention Beacons refresh for the active persona.
    RefreshBeacons,
    /// Synthesize and speak `text` aloud using the active persona's voice configuration.
    SpeakText {
        /// Text content to synthesize.
        text: String,
    },
    /// Stop any currently active text-to-speech playback.
    StopSpeaking,
}

/// Events pushed from the Tokio runtime to the GPUI UI thread.
#[derive(Debug, Clone)]
pub enum UiEvent {
    /// Initial or refreshed conversation list and selected thread messages.
    Hydrated {
        /// Active persona display name.
        persona_name: String,
        /// Conversations owned by the active persona.
        conversations: Vec<ConversationRecord>,
        /// Currently selected conversation.
        active_conversation: ConversationId,
        /// Chronological messages in `active_conversation`.
        messages: Vec<MessageRecord>,
    },
    /// Metadata-only conversation list update without replacing active messages or streams.
    ConversationsUpdated {
        /// Owning persona of this conversation list.
        persona_id: PersonaId,
        /// Conversations owned by the active persona.
        conversations: Vec<ConversationRecord>,
        /// Currently selected conversation reported by backend (never overrides UI selection).
        active_conversation: ConversationId,
    },
    /// Reloaded typography configuration and pre-validated font blobs from disk.
    TypographyUpdated {
        /// Reloaded typography settings (boxed to keep `UiEvent` compact).
        config: Box<TypographyConfig>,
        /// Validated font file byte buffers ready for deduplicated GPUI registration.
        font_blobs: Vec<Vec<u8>>,
        /// Non-fatal config or font warnings discovered during reload.
        warnings: Vec<String>,
    },
    /// A new message was committed or initialized (e.g., user prompt or streaming placeholder).
    MessageAdded(MessageRecord),
    /// Binds a streaming assistant `message_id` to an authoritative `turn_id` generation.
    TurnStarted {
        /// Owning conversation.
        conversation_id: ConversationId,
        /// Placeholder assistant message ID.
        message_id: MessageId,
        /// Unique generation turn identity.
        turn_id: TurnId,
    },
    /// Incremental visible content delta for a streaming assistant message.
    StreamContentDelta {
        /// Owning conversation.
        conversation_id: ConversationId,
        /// Message being streamed.
        message_id: MessageId,
        /// Generation turn identity.
        turn_id: TurnId,
        /// Text chunk to append.
        delta: String,
    },
    /// Incremental reasoning delta for a streaming assistant message.
    StreamReasoningDelta {
        /// Owning conversation.
        conversation_id: ConversationId,
        /// Message being streamed.
        message_id: MessageId,
        /// Generation turn identity.
        turn_id: TurnId,
        /// Reasoning chunk to append.
        delta: String,
    },
    /// Streaming generation finished normally with authoritative final persisted fields.
    StreamFinished {
        /// Owning conversation.
        conversation_id: ConversationId,
        /// Completed message ID.
        message_id: MessageId,
        /// Generation turn identity.
        turn_id: TurnId,
        /// Final persisted visible response text.
        final_content: String,
        /// Final persisted internal reasoning trace, if any.
        final_reasoning: Option<String>,
        /// Final completion token count if reported.
        token_count: Option<u32>,
    },
    /// Streaming generation was cancelled mid-stream (partial content preserved).
    StreamCancelled {
        /// Owning conversation.
        conversation_id: ConversationId,
        /// Cancelled message ID.
        message_id: MessageId,
        /// Generation turn identity.
        turn_id: TurnId,
        /// Final persisted partial visible text.
        final_content: String,
        /// Final persisted partial reasoning trace, if any.
        final_reasoning: Option<String>,
    },
    /// Streaming or engine command failed with an explicit error.
    StreamError {
        /// Associated conversation ID, if scoped to a conversation turn.
        conversation_id: Option<ConversationId>,
        /// Associated message ID, if a placeholder message was created.
        message_id: Option<MessageId>,
        /// Generation turn identity, if scoped to a conversation turn.
        turn_id: Option<TurnId>,
        /// Authoritative final content persisted to SQLite, if any.
        final_content: Option<String>,
        /// Authoritative final reasoning persisted to SQLite, if any.
        final_reasoning: Option<String>,
        /// Exact error description.
        error: String,
    },
    /// Dreadnought engine health and active model changed.
    EngineStatus {
        /// Current health state.
        state: EngineHealthState,
        /// Discovered or configured model identifier.
        model_id: Option<String>,
        /// Probe latency in ms.
        latency_ms: Option<u64>,
        /// Error detail when unavailable/unreachable.
        error_summary: Option<String>,
    },
    /// Persona roster, active persona, emotion inspector, and memory count updated.
    PersonasUpdated {
        /// All available personas.
        personas: Vec<PersonaRecord>,
        /// Currently active persona (boxed to keep `UiEvent` compact).
        active_persona: Box<PersonaRecord>,
        /// Current affective inspector state for `active_persona`.
        emotion: EmotionInspectorState,
        /// Scoped Engram fact count for `active_persona`.
        fact_count: usize,
    },
    /// Live heartbeat or stimulus update for the active persona's emotion state.
    EmotionStateUpdated(EmotionInspectorState),
    /// Scoped Engram memory fact count updated.
    MemoryFactsUpdated {
        /// Owning persona ID.
        persona_id: PersonaId,
        /// Valid stored fact count in scope.
        fact_count: usize,
    },
    /// Tracked `~/library` file roster updated.
    LibraryFilesUpdated(Vec<LibraryFileRecord>),
    /// Active Chain of Verification toggle state updated.
    VerificationSettingChanged(bool),
    /// Live Chain of Verification stage progression for a turn.
    VerificationProgress {
        /// Owning conversation.
        conversation_id: ConversationId,
        /// Assistant message being verified.
        message_id: MessageId,
        /// Generation turn identity.
        turn_id: TurnId,
        /// Current CoV step.
        stage: VerifyStage,
    },
    /// Completed Chain of Verification provenance report ready for UI inspection.
    VerificationReportReady {
        /// Owning conversation.
        conversation_id: ConversationId,
        /// Verified assistant message ID.
        message_id: MessageId,
        /// Originating generation turn identity (`None` when hydrated from SQLite).
        turn_id: Option<TurnId>,
        /// Structured provenance report.
        report: Box<VerificationReport>,
    },
    /// Calendar events, tasks, and routines snapshot updated.
    CalendarUpdated {
        /// Current calendar events.
        events: Vec<CalendarEvent>,
        /// Current tasks.
        tasks: Vec<TaskRecord>,
        /// Configured recurring routines.
        routines: Vec<RoutineRecord>,
    },
    /// Active Rig agent tools toggle state updated.
    ToolsSettingChanged(bool),
    /// Live or hydrated tool invocation execution card updated.
    ToolExecutionUpdated(ToolExecutionRecord),
    /// Scoped Attention Beacons, per-kind rules, Quiet Hours config, and optional toast updated.
    BeaconsUpdated {
        /// Beacons visible to the currently active persona (`Global | Persona(active)`).
        beacons: Vec<Beacon>,
        /// Effective per-kind rules across all 10 beacon kinds.
        rules: Vec<BeaconRule>,
        /// Active Quiet Hours / Focus Mode / Reduced Motion settings.
        quiet_config: QuietHoursConfig,
        /// Newly arrived non-suppressed Urgent/Critical toast candidate, if any.
        toast_beacon: Option<Box<Beacon>>,
    },
}

/// Shared UI bridge passed to GPUI views.
pub struct UiBridge {
    /// Outbound command sender to Tokio runtime.
    pub cmd_tx: mpsc::Sender<UiCommand>,
    /// Inbound UI event receiver drained inside GPUI `cx.spawn`.
    pub event_rx: Option<mpsc::Receiver<UiEvent>>,
    /// Live watch receiver for centralized progress tracking.
    pub progress_rx: watch::Receiver<ProgressSnapshot>,
    /// Live watch receiver for centralized 1s heartbeat diagnostics.
    pub heartbeat_rx: watch::Receiver<HeartbeatDiagnostics>,
    /// Initial typography configuration.
    pub typography: TypographyConfig,
}
