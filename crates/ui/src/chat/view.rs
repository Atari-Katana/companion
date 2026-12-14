//! Primary GPUI chat workspace view bridging Tokio events without blocking rendering.
//!
//! 1. Responsibility: Manages conversation state, streaming updates, error banners, and panel toggles.
//! 2. Why it exists: Serves as the root interactive view of `dreadnought-chat`.
//! 3. Architectural boundaries: GPUI view layer; sends `UiCommand` and receives `UiEvent`/`watch` snapshots.
//! 4. Dependencies: `gpui`, `tokio`, `dreadnought-{core,heartbeat,progress}`, `crate::{bridge,chat,diagnostics,theme,typography}`.
//! 5. Relationships: Created by `crates/app/src/gui.rs` and tested in `crates/ui/tests/ui_tests.rs`.

use std::collections::{HashMap, HashSet};

use dreadnought_core::{
    Beacon, BeaconRule, CalendarEvent, ConversationId, ConversationRecord, EngineHealthState,
    LibraryFileRecord, MessageId, MessageRecord, MessageStatus, PersonaRecord, QuietHoursConfig,
    RoutineRecord, TaskPriority, TaskRecord, ToolExecutionRecord, VerificationReport, VerifyStage,
};
use dreadnought_emotion::EmotionInspectorState;
use dreadnought_heartbeat::HeartbeatDiagnostics;
use dreadnought_progress::ProgressSnapshot;
use gpui::{Context, FocusHandle, Focusable, GpuSpecs, ScrollHandle, Window, div, prelude::*};
use tokio::sync::{mpsc, watch};

use crate::beacons::BeaconFilterTab;
use crate::bridge::{UiBridge, UiCommand};
use crate::calendar::CalendarTab;
use crate::chat::chrome::{
    HeaderCallbacks, HeaderProps, SidebarProps, render_error_banner, render_header,
    render_operation_error_banners, render_sidebar,
};
use crate::chat::composer::{ChatComposer, ComposerAction};
use crate::chat::message_view::{MessageCardProps, MessageVerifyContext, render_message_card};
use crate::theme::ThemeColors;
use crate::typography::FontManager;

/// Root GPUI conversational workspace view.
pub struct ChatWorkspaceView {
    theme: ThemeColors,
    pub(super) fonts: FontManager,
    cmd_tx: mpsc::Sender<UiCommand>,
    progress_rx: watch::Receiver<ProgressSnapshot>,
    heartbeat_rx: watch::Receiver<HeartbeatDiagnostics>,
    pub(super) persona_name: String,
    pub(super) personas: Vec<PersonaRecord>,
    pub(super) active_persona: Option<PersonaRecord>,
    pub(super) emotion: Option<EmotionInspectorState>,
    pub(super) fact_count: usize,
    pub(super) conversations: Vec<ConversationRecord>,
    pub(super) active_conversation: Option<ConversationId>,
    pub(super) messages: Vec<MessageRecord>,
    pub(super) expanded_reasoning: HashSet<MessageId>,
    pub(super) expanded_verifications: HashSet<MessageId>,
    pub(super) verify_enabled: bool,
    pub(super) tools_enabled: bool,
    pub(super) verify_stages: HashMap<MessageId, VerifyStage>,
    pub(super) verify_reports: HashMap<MessageId, VerificationReport>,
    pub(super) tool_executions: HashMap<MessageId, Vec<ToolExecutionRecord>>,
    pub(super) library_files: Vec<LibraryFileRecord>,
    pub(super) calendar_events: Vec<CalendarEvent>,
    pub(super) calendar_tasks: Vec<TaskRecord>,
    pub(super) calendar_routines: Vec<RoutineRecord>,
    pub(super) calendar_tab: CalendarTab,
    pub(super) draft_task_priority: TaskPriority,
    pub(super) draft_timezone: String,
    pub(super) composer: ChatComposer,
    pub(super) scroll_handle: ScrollHandle,
    pub(super) engine_state: EngineHealthState,
    pub(super) engine_model: Option<String>,
    pub(super) engine_latency_ms: Option<u64>,
    pub(super) banner_error: Option<String>,
    pub(super) show_diagnostics: bool,
    pub(super) show_personas: bool,
    pub(super) show_library: bool,
    pub(super) show_calendar: bool,
    pub(super) show_beacons: bool,
    pub(super) show_beacon_settings: bool,
    pub(super) beacon_pulse: bool,
    pub(super) beacon_tab: BeaconFilterTab,
    pub(super) beacons: Vec<Beacon>,
    pub(super) beacon_rules: Vec<BeaconRule>,
    pub(super) quiet_config: QuietHoursConfig,
    pub(super) toast_beacon: Option<Beacon>,
    pub(super) gpu_specs: Option<GpuSpecs>,
    pub(super) platform_label: String,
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
                            view.apply_ui_event(ev);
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
                let show = this
                    .read_with(cx, |view, _| view.show_diagnostics)
                    .unwrap_or(false);
                if show && this.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            }
        })
        .detach();

        Self {
            theme: ThemeColors::default(),
            fonts,
            cmd_tx: bridge.cmd_tx,
            progress_rx: bridge.progress_rx,
            heartbeat_rx: bridge.heartbeat_rx,
            persona_name: "Dreadnought".to_owned(),
            personas: Vec::new(),
            active_persona: None,
            emotion: None,
            fact_count: 0,
            conversations: Vec::new(),
            active_conversation: None,
            messages: Vec::new(),
            expanded_reasoning: HashSet::new(),
            expanded_verifications: HashSet::new(),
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
            composer: ChatComposer::new(cx.focus_handle()),
            scroll_handle: ScrollHandle::new(),
            engine_state: EngineHealthState::Unknown,
            engine_model: None,
            engine_latency_ms: None,
            banner_error: None,
            show_diagnostics: false,
            show_personas: false,
            show_library: false,
            show_calendar: false,
            show_beacons: false,
            show_beacon_settings: false,
            beacon_pulse: false,
            beacon_tab: BeaconFilterTab::All,
            beacons: Vec::new(),
            beacon_rules: Vec::new(),
            quiet_config: QuietHoursConfig::default(),
            toast_beacon: None,
            gpu_specs,
            platform_label,
        }
    }

    fn is_streaming(&self) -> bool {
        self.messages
            .iter()
            .any(|m| m.status == MessageStatus::Streaming)
    }

    pub(super) fn send_cmd(&self, cmd: UiCommand) {
        let _ = self.cmd_tx.try_send(cmd);
    }

    fn dispatch_submit_or_stop(&mut self) {
        if self.is_streaming() {
            if let Some(cid) = self.active_conversation {
                self.send_cmd(UiCommand::CancelGeneration {
                    conversation_id: cid,
                });
            }
        } else if let Some(text) = self.composer.take_submit_text()
            && let Some(cid) = self.active_conversation
        {
            self.banner_error = None;
            self.send_cmd(UiCommand::SendMessage {
                conversation_id: cid,
                text,
            });
        }
    }
}

impl Focusable for ChatWorkspaceView {
    fn focus_handle(&self, _cx: &gpui::App) -> FocusHandle {
        self.composer.focus_handle().clone()
    }
}

impl Render for ChatWorkspaceView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme;
        let streaming = self.is_streaming();
        let recent_errors = self.progress_rx.borrow().recent_errors.clone();
        let hb_snap = self.heartbeat_rx.borrow().clone();

        let sidebar = render_sidebar(
            SidebarProps {
                persona_name: &self.persona_name,
                conversations: &self.conversations,
                active_conversation: self.active_conversation,
                fonts: &self.fonts,
                theme: &theme,
            },
            cx,
            |this| this.send_cmd(UiCommand::NewConversation),
            |this, cid| {
                this.send_cmd(UiCommand::SelectConversation {
                    conversation_id: cid,
                });
            },
        );

        let emotion_badge = self
            .emotion
            .as_ref()
            .map(|e| format!("{} {}", e.emoji, e.dominant_label()));
        let new_lib_files = self.new_library_files();

        let header = render_header(
            HeaderProps {
                engine_state: &self.engine_state,
                engine_model: self.engine_model.as_deref(),
                engine_latency_ms: self.engine_latency_ms,
                gpu_specs: self.gpu_specs.as_ref(),
                platform_label: &self.platform_label,
                emotion_badge: emotion_badge.as_deref(),
                verify_enabled: self.verify_enabled,
                tools_enabled: self.tools_enabled,
                show_library: self.show_library,
                new_library_count: new_lib_files.len(),
                show_calendar: self.show_calendar,
                show_personas: self.show_personas,
                beacons: &self.beacons,
                show_beacons: self.show_beacons,
                focus_mode: self.quiet_config.focus_mode,
                reduced_motion: self.quiet_config.reduced_motion,
                beacon_pulse: self.beacon_pulse,
                show_diagnostics: self.show_diagnostics,
                fonts: &self.fonts,
                theme: &theme,
            },
            cx,
            HeaderCallbacks {
                on_toggle_verify: |this: &mut Self, cx: &mut Context<Self>| {
                    this.verify_enabled = !this.verify_enabled;
                    this.send_cmd(UiCommand::SetVerificationEnabled(this.verify_enabled));
                    cx.notify();
                },
                on_toggle_tools: |this: &mut Self, cx: &mut Context<Self>| {
                    this.tools_enabled = !this.tools_enabled;
                    this.send_cmd(UiCommand::SetToolsEnabled(this.tools_enabled));
                    cx.notify();
                },
                on_toggle_library: |this: &mut Self, cx: &mut Context<Self>| {
                    this.show_library = !this.show_library;
                    cx.notify();
                },
                on_toggle_calendar: |this: &mut Self, cx: &mut Context<Self>| {
                    this.show_calendar = !this.show_calendar;
                    cx.notify();
                },
                on_toggle_personas: |this: &mut Self, cx: &mut Context<Self>| {
                    this.show_personas = !this.show_personas;
                    cx.notify();
                },
                on_toggle_beacons: |this: &mut Self, cx: &mut Context<Self>| {
                    this.toggle_beacon_drawer();
                    cx.notify();
                },
                on_toggle_diagnostics: |this: &mut Self, cx: &mut Context<Self>| {
                    this.show_diagnostics = !this.show_diagnostics;
                    cx.notify();
                },
            },
        );

        let mut main_col = div()
            .flex_1()
            .h_full()
            .flex()
            .flex_col()
            .bg(theme.bg_canvas)
            .child(header);

        if let Some(err) = self.banner_error.clone() {
            main_col = main_col.child(render_error_banner(
                "dismiss-banner-err",
                err,
                &self.fonts,
                &theme,
                cx,
                |this, cx| {
                    this.banner_error = None;
                    cx.notify();
                },
            ));
        }

        main_col = main_col.children(render_operation_error_banners(
            &recent_errors,
            &self.fonts,
            &theme,
            cx,
            |this, op_id| {
                this.send_cmd(UiCommand::DismissProgressError {
                    operation_id: op_id,
                });
            },
        ));

        main_col = self.append_active_panels(main_col, &new_lib_files, &hb_snap, &theme, cx);

        let messages_list = div()
            .id("chat-message-scroll")
            .track_scroll(&self.scroll_handle)
            .flex_1()
            .flex()
            .flex_col()
            .gap_3()
            .p_4()
            .overflow_y_scroll()
            .children(self.messages.iter().map(|msg| {
                render_message_card(
                    MessageCardProps {
                        msg,
                        expanded_reasoning: &self.expanded_reasoning,
                        verify: MessageVerifyContext {
                            stage: self.verify_stages.get(&msg.id),
                            report: self.verify_reports.get(&msg.id),
                            expanded: self.expanded_verifications.contains(&msg.id),
                        },
                        tool_executions: self
                            .tool_executions
                            .get(&msg.id)
                            .map_or(&[], Vec::as_slice),
                        fonts: &self.fonts,
                        theme: &theme,
                    },
                    cx,
                    |this, id| this.toggle_reasoning(id),
                    |this, id| this.toggle_verification_panel(id),
                )
            }));

        let composer_el = self.composer.render(
            streaming,
            &self.fonts,
            &theme,
            cx,
            |this, event, _, cx| {
                let is_streaming = this.is_streaming();
                if let Some(ComposerAction::Submit(text)) =
                    this.composer.handle_key_down(event, is_streaming, cx)
                    && let Some(cid) = this.active_conversation
                {
                    this.banner_error = None;
                    this.send_cmd(UiCommand::SendMessage {
                        conversation_id: cid,
                        text,
                    });
                }
                cx.notify();
            },
            |this, _, cx| {
                this.dispatch_submit_or_stop();
                cx.notify();
            },
        );

        main_col = main_col.child(messages_list).child(composer_el);

        div()
            .size_full()
            .flex()
            .flex_row()
            .bg(theme.bg_canvas)
            .text_color(theme.text_primary)
            .on_key_down(cx.listener(|this, ev: &gpui::KeyDownEvent, _, cx| {
                if ev.keystroke.modifiers.control
                    && ev.keystroke.modifiers.shift
                    && ev.keystroke.key.eq_ignore_ascii_case("b")
                {
                    this.toggle_beacon_drawer();
                    cx.notify();
                }
            }))
            .child(sidebar)
            .child(main_col)
    }
}
