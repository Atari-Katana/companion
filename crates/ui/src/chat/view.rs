//! Primary GPUI Solstice Atelier workbench view bridging Tokio events without blocking rendering.
//!
//! 1. Responsibility: Manages conversation state, theme mode, single-slot inspector, and 4-region layout.
//! 2. Why it exists: Serves as the root interactive GPUI view of Companion.
//! 3. Architectural boundaries: GPUI view layer; sends `UiCommand` and receives `UiEvent`/`watch` snapshots.
//! 4. Dependencies: `gpui`, `tokio`, `companion-{core,heartbeat,progress}`, `crate::{beacons,bridge,chat,layout,library_panel,text_input,theme,typography}`.
//! 5. Relationships: Created by `crates/app/src/gui.rs` and tested in `crates/ui/tests/`.

use std::collections::{HashMap, HashSet};

use companion_core::{
    Beacon, BeaconRule, BeaconState, CalendarEvent, ConversationId, ConversationRecord,
    EngineHealthState, LibraryFileRecord, MessageId, MessageRecord, MessageStatus, PersonaId,
    PersonaRecord, QuietHoursConfig, RoutineRecord, TaskPriority, TaskRecord, ToolExecutionRecord,
    VerificationReport, VerifyStage,
};
use companion_emotion::EmotionInspectorState;
use companion_heartbeat::HeartbeatDiagnostics;
use companion_progress::ProgressSnapshot;
use gpui::{Context, FocusHandle, Focusable, GpuSpecs, ScrollHandle, Window, div, prelude::*};
use tokio::sync::{mpsc, watch};

use crate::beacons::BeaconFilterTab;
use crate::bridge::{UiBridge, UiCommand, UiEvent};
use crate::calendar::CalendarTab;
use crate::chat::composer::ChatComposer;
use crate::chat::stream_state::ChatStreamState;
use crate::layout::{
    ActivityRailCallbacks, ActivityRailProps, InspectorPane, StatusFooterProps,
    render_activity_rail, render_status_footer,
};
use crate::text_input::UiTextInput;
use crate::theme::{ThemeColors, ThemeMode};
use crate::typography::FontManager;

/// Root GPUI Solstice Atelier workbench view.
pub struct ChatWorkspaceView {
    pub(crate) theme_mode: ThemeMode,
    pub(crate) theme: ThemeColors,
    pub(crate) fonts: FontManager,
    cmd_tx: mpsc::Sender<UiCommand>,
    progress_rx: watch::Receiver<ProgressSnapshot>,
    heartbeat_rx: watch::Receiver<HeartbeatDiagnostics>,
    pub(crate) persona_name: String,
    pub(crate) personas: Vec<PersonaRecord>,
    pub(crate) active_persona: Option<PersonaRecord>,
    pub(crate) emotion: Option<EmotionInspectorState>,
    pub(crate) fact_count: usize,
    pub(crate) conversations: Vec<ConversationRecord>,
    pub(crate) active_conversation: Option<ConversationId>,
    pub(crate) messages: Vec<MessageRecord>,
    pub(crate) stream_state: ChatStreamState,
    pub(crate) expanded_reasoning: HashSet<MessageId>,
    pub(crate) expanded_verifications: HashSet<MessageId>,
    pub(crate) copied_code_id: Option<String>,
    pub(crate) verify_enabled: bool,
    pub(crate) tools_enabled: bool,
    pub(crate) verify_stages: HashMap<MessageId, VerifyStage>,
    pub(crate) verify_reports: HashMap<MessageId, VerificationReport>,
    pub(crate) tool_executions: HashMap<MessageId, Vec<ToolExecutionRecord>>,
    pub(crate) library_files: Vec<LibraryFileRecord>,
    pub(crate) calendar_events: Vec<CalendarEvent>,
    pub(crate) calendar_tasks: Vec<TaskRecord>,
    pub(crate) calendar_routines: Vec<RoutineRecord>,
    pub(crate) calendar_tab: CalendarTab,
    pub(crate) draft_task_priority: TaskPriority,
    pub(crate) draft_timezone: String,
    pub(crate) cal_title_input: UiTextInput,
    pub(crate) cal_when_input: UiTextInput,
    pub(crate) cal_rrule_input: UiTextInput,
    pub(crate) persona_name_input: UiTextInput,
    pub(crate) persona_prompt_input: UiTextInput,
    pub(crate) persona_voice_provider_input: UiTextInput,
    pub(crate) persona_voice_id_input: UiTextInput,
    pub(crate) pending_delete_persona: Option<PersonaId>,
    pub(crate) thread_rename_input: UiTextInput,
    pub(crate) renaming_conversation: Option<ConversationId>,
    pub(crate) composer: ChatComposer,
    pub(crate) scroll_handle: ScrollHandle,
    pub(crate) engine_state: EngineHealthState,
    pub(crate) engine_model: Option<String>,
    pub(crate) engine_latency_ms: Option<u64>,
    pub(crate) engine_banner_error: Option<String>,
    pub(crate) action_banner_error: Option<String>,
    pub(crate) active_inspector: Option<InspectorPane>,
    pub(crate) show_beacon_settings: bool,
    pub(crate) beacon_pulse: bool,
    pub(crate) beacon_tab: BeaconFilterTab,
    pub(crate) beacons: Vec<Beacon>,
    pub(crate) beacon_rules: Vec<BeaconRule>,
    pub(crate) quiet_config: QuietHoursConfig,
    pub(crate) toast_beacon: Option<Beacon>,
    pub(crate) toast_generation: u64,
    pub(crate) gpu_specs: Option<GpuSpecs>,
    pub(crate) platform_label: String,
}

impl ChatWorkspaceView {
    /// Constructs a new `ChatWorkspaceView`, loading user fonts and spawning the async event bridge.
    pub fn new(
        mut bridge: UiBridge,
        gpu_specs: Option<GpuSpecs>,
        platform_label: String,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut fonts = FontManager::from_config(bridge.typography.clone());
        fonts.reload_in_gpui(cx);

        if let Some(mut event_rx) = bridge.event_rx.take() {
            cx.spawn(async move |this, cx| {
                while let Some(ev) = event_rx.recv().await {
                    let ok = this
                        .update(cx, |view, cx| {
                            view.apply_ui_event_in_cx(ev, cx);
                            cx.notify();
                        })
                        .is_ok();
                    if !ok {
                        break;
                    }
                }
            })
            .detach();
        }

        let mut progress_rx = bridge.progress_rx.clone();
        cx.spawn(async move |this, cx| {
            while progress_rx.changed().await.is_ok() {
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            }
        })
        .detach();

        let mut heartbeat_rx = bridge.heartbeat_rx.clone();
        cx.spawn(async move |this, cx| {
            while heartbeat_rx.changed().await.is_ok() {
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            }
        })
        .detach();

        let theme_mode = ThemeMode::VictorianParchment;
        Self {
            theme_mode,
            theme: ThemeColors::for_mode(theme_mode),
            fonts,
            cmd_tx: bridge.cmd_tx,
            progress_rx: bridge.progress_rx,
            heartbeat_rx: bridge.heartbeat_rx,
            persona_name: "Companion".to_owned(),
            personas: Vec::new(),
            active_persona: None,
            emotion: None,
            fact_count: 0,
            conversations: Vec::new(),
            active_conversation: None,
            messages: Vec::new(),
            stream_state: ChatStreamState::default(),
            expanded_reasoning: HashSet::new(),
            expanded_verifications: HashSet::new(),
            copied_code_id: None,
            verify_enabled: false,
            tools_enabled: false,
            verify_stages: HashMap::new(),
            verify_reports: HashMap::new(),
            tool_executions: HashMap::new(),
            library_files: Vec::new(),
            calendar_events: Vec::new(),
            calendar_tasks: Vec::new(),
            calendar_routines: Vec::new(),
            calendar_tab: CalendarTab::Agenda,
            draft_task_priority: TaskPriority::Medium,
            draft_timezone: "UTC".to_owned(),
            cal_title_input: UiTextInput::new(
                "cal-title-input",
                "Title (event / task / routine)",
                cx.focus_handle(),
            ),
            cal_when_input: UiTextInput::new(
                "cal-when-input",
                "+1h / +30m / +2d or RFC3339",
                cx.focus_handle(),
            ),
            cal_rrule_input: UiTextInput::new(
                "cal-rrule-input",
                "RRULE (e.g. FREQ=DAILY;INTERVAL=1)",
                cx.focus_handle(),
            ),
            persona_name_input: UiTextInput::new(
                "persona-name-input",
                "Persona name (blank = auto)",
                cx.focus_handle(),
            ),
            persona_prompt_input: UiTextInput::new(
                "persona-prompt-input",
                "System prompt",
                cx.focus_handle(),
            ),
            persona_voice_provider_input: UiTextInput::new(
                "persona-voice-provider-input",
                "Voice provider (e.g. kokoro)",
                cx.focus_handle(),
            ),
            persona_voice_id_input: UiTextInput::new(
                "persona-voice-id-input",
                "Voice ID (e.g. af_sky)",
                cx.focus_handle(),
            ),
            pending_delete_persona: None,
            thread_rename_input: UiTextInput::new(
                "thread-rename-input",
                "New thread title",
                cx.focus_handle(),
            ),
            renaming_conversation: None,
            composer: ChatComposer::new(cx.focus_handle()),
            scroll_handle: ScrollHandle::new(),
            engine_state: EngineHealthState::Unknown,
            engine_model: None,
            engine_latency_ms: None,
            engine_banner_error: None,
            action_banner_error: None,
            active_inspector: None,
            show_beacon_settings: false,
            beacon_pulse: false,
            beacon_tab: BeaconFilterTab::All,
            beacons: Vec::new(),
            beacon_rules: Vec::new(),
            quiet_config: QuietHoursConfig::default(),
            toast_beacon: None,
            toast_generation: 0,
            gpu_specs,
            platform_label,
        }
    }

    pub(crate) fn is_streaming(&self) -> bool {
        self.messages
            .iter()
            .any(|m| m.status == MessageStatus::Streaming)
    }

    pub(crate) fn send_cmd(&self, cmd: UiCommand) {
        if let Err(err) = self.cmd_tx.try_send(cmd) {
            tracing::warn!(?err, "Failed to enqueue UiCommand onto bridge channel");
        }
    }

    pub(super) fn dispatch_submit_or_stop(&mut self) {
        if self.is_streaming() {
            if let Some(cid) = self.active_conversation {
                self.send_cmd(UiCommand::CancelGeneration {
                    conversation_id: cid,
                });
            }
            return;
        }
        let Some(cid) = self.active_conversation else {
            if !self.composer.text().trim().is_empty() {
                self.action_banner_error =
                    Some("Wait for conversation hydration before sending.".to_owned());
            }
            return;
        };
        if let Some(text) = self.composer.take_submit_text() {
            self.action_banner_error = None;
            self.send_cmd(UiCommand::SendMessage {
                conversation_id: cid,
                text,
            });
        }
    }

    /// Processes a [`UiEvent`] with GPUI `Context` access (handling `TypographyUpdated` via `App`).
    pub fn apply_ui_event_in_cx(&mut self, event: UiEvent, cx: &mut Context<Self>) {
        match event {
            UiEvent::TypographyUpdated {
                config,
                font_blobs,
                warnings,
            } => self
                .fonts
                .apply_preloaded(*config, font_blobs, warnings, cx),
            other => {
                let prev_gen = self.toast_generation;
                self.apply_ui_event(other);
                if self.toast_beacon.is_some() && self.toast_generation != prev_gen {
                    let generation = self.toast_generation;
                    let secs = self.quiet_config.toast_timeout_secs.clamp(1, 60);
                    cx.spawn(async move |this, cx| {
                        cx.background_executor()
                            .timer(std::time::Duration::from_secs(secs))
                            .await;
                        let _ = this.update(cx, |view, cx| {
                            if view.dismiss_toast_if_generation(generation) {
                                cx.notify();
                            }
                        });
                    })
                    .detach();
                }
            }
        }
    }

    pub(crate) fn submit_create_persona(&mut self) {
        let typed = self.persona_name_input.text().trim().to_owned();
        let name = if typed.is_empty() {
            (1..)
                .map(|n| format!("Persona {n}"))
                .find(|cand| {
                    !self
                        .personas
                        .iter()
                        .any(|p| p.name.eq_ignore_ascii_case(cand))
                })
                .unwrap_or_else(|| "Persona".to_owned())
        } else {
            typed
        };
        let prompt = self.persona_prompt_input.text().trim();
        let system_prompt = if prompt.is_empty() {
            "You are a helpful, attentive companion.".to_owned()
        } else {
            prompt.to_owned()
        };
        let vp = self.persona_voice_provider_input.text().trim();
        let vid = self.persona_voice_id_input.text().trim();
        self.send_cmd(UiCommand::CreatePersona {
            name,
            system_prompt,
            voice_provider: if vp.is_empty() {
                "none".to_owned()
            } else {
                vp.to_owned()
            },
            voice_id: if vid.is_empty() {
                "default".to_owned()
            } else {
                vid.to_owned()
            },
        });
        self.persona_name_input.clear();
        self.persona_prompt_input.clear();
    }

    pub(crate) fn submit_save_active_persona(&mut self) {
        let Some(mut updated) = self.active_persona.clone() else {
            return;
        };
        let name = self.persona_name_input.text().trim();
        if !name.is_empty() {
            updated.name = name.to_owned();
        }
        let prompt = self.persona_prompt_input.text().trim();
        if !prompt.is_empty() {
            updated.system_prompt = prompt.to_owned();
        }
        let vp = self.persona_voice_provider_input.text().trim();
        if !vp.is_empty() {
            updated.voice_config.provider_label = vp.to_owned();
        }
        let vid = self.persona_voice_id_input.text().trim();
        if !vid.is_empty() {
            updated.voice_config.voice_id = vid.to_owned();
        }
        self.send_cmd(UiCommand::UpdatePersona(updated));
    }
}

impl Focusable for ChatWorkspaceView {
    fn focus_handle(&self, _cx: &gpui::App) -> FocusHandle {
        self.composer.focus_handle().clone()
    }
}

impl Render for ChatWorkspaceView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme;
        let streaming = self.is_streaming();
        let recent_errors = self.progress_rx.borrow().recent_errors.clone();
        let hb_snap = self.heartbeat_rx.borrow().clone();
        let new_lib_files = self.new_library_files();

        let active_title = self
            .active_conversation
            .and_then(|id| self.conversations.iter().find(|c| c.id == id))
            .map(|c| c.title.as_str());

        let activity_rail = render_activity_rail(
            ActivityRailProps {
                active_inspector: self.active_inspector,
                focus_mode: self.quiet_config.focus_mode,
                thread_count: self.conversations.len(),
                active_beacon_count: self
                    .beacons
                    .iter()
                    .filter(|b| b.state == BeaconState::Active)
                    .count(),
                beacon_pulse: self.beacon_pulse && !self.quiet_config.reduced_motion,
                schedule_count: self.calendar_events.len() + self.calendar_tasks.len(),
                pending_library_count: new_lib_files.len(),
                fonts: &self.fonts,
                theme: &theme,
            },
            ActivityRailCallbacks {
                on_toggle_pane: |this: &mut Self, pane| this.toggle_inspector(pane),
                on_toggle_focus: |this: &mut Self| {
                    let next = !this.quiet_config.focus_mode;
                    this.quiet_config.focus_mode = next;
                    this.send_cmd(UiCommand::SetFocusMode(next));
                },
            },
            cx,
        );

        let center_col = self.render_center_stage(
            active_title,
            &recent_errors,
            &new_lib_files,
            streaming,
            &theme,
            window,
            cx,
        );

        let mut workspace_row = div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_row()
            .child(activity_rail)
            .child(center_col);

        if let Some(pane) = self.active_inspector {
            workspace_row = workspace_row
                .child(self.render_inspector_studio(pane, &hb_snap, &theme, window, cx));
        }

        let emotion_summary = self
            .emotion
            .as_ref()
            .map(|e| format!("{} {}", e.emoji, e.dominant_label()));
        let footer = render_status_footer(
            StatusFooterProps {
                engine_state: self.engine_state.clone(),
                engine_model: self.engine_model.as_deref(),
                engine_latency_ms: self.engine_latency_ms,
                gpu_specs: self.gpu_specs.as_ref(),
                platform_label: &self.platform_label,
                persona_name: &self.persona_name,
                emotion_summary: emotion_summary.as_deref(),
                fact_count: self.fact_count,
                beacons: &self.beacons,
                beacons_open: self.active_inspector == Some(InspectorPane::Beacons),
                focus_mode: self.quiet_config.focus_mode,
                reduced_motion: self.quiet_config.reduced_motion,
                beacon_pulse: self.beacon_pulse,
                heartbeat: &hb_snap,
                fonts: &self.fonts,
                theme: &theme,
            },
            cx,
            |this, cx| {
                this.toggle_beacon_drawer();
                cx.notify();
            },
        );

        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(theme.bg_canvas)
            .text_color(theme.text_primary)
            .on_key_down(cx.listener(|this, ev: &gpui::KeyDownEvent, _, cx| {
                let ks = &ev.keystroke;
                if ks.modifiers.control && ks.modifiers.shift && ks.key.eq_ignore_ascii_case("b") {
                    this.toggle_beacon_drawer();
                    cx.notify();
                } else if ks.key == "escape" && this.active_inspector.is_some() {
                    this.set_inspector(None);
                    cx.notify();
                }
            }))
            .child(workspace_row)
            .child(footer)
    }
}
