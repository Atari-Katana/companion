//! Single-slot right-hand `390px` Inspector Studio rendering the active [`InspectorPane`].
//!
//! 1. Responsibility: Renders Threads, Beacons/Settings, Schedule, Library, Personas, or Diagnostics.
//! 2. Why it exists: Replaces multi-panel vertical stacking with a calm single-slot studio drawer.
//! 3. Architectural boundaries: Submodule over `ChatWorkspaceView` inside `crates/ui/src/layout`.
//! 4. Dependencies: `chrono`, `gpui`, `companion-{core,heartbeat}`, `crate::{beacons,calendar,chat,diagnostics,library_panel,persona_panel,primitives,theme,typography}`.
//! 5. Relationships: Conditionally mounted on the right edge of `ChatWorkspaceView::render`.

use chrono::{Duration, Utc};
use companion_core::{
    Beacon, ConversationId, ConversationRecord, FontRole, SourceRef, TaskPriority,
};
use companion_heartbeat::HeartbeatDiagnostics;
use gpui::{Context, Div, FontWeight, SharedString, div, prelude::*, px};

use crate::beacons::{
    BeaconDrawerCallbacks, BeaconDrawerProps, BeaconSettingsCallbacks, BeaconSettingsProps,
    render_beacon_drawer, render_beacon_settings,
};
use crate::bridge::UiCommand;
use crate::calendar::{CalendarCallbacks, CalendarPanelProps, CalendarTab, render_calendar_panel};
use crate::chat::view::ChatWorkspaceView;
use crate::diagnostics::render_diagnostics_panel;
use crate::layout::InspectorPane;
use crate::library_panel::{LibraryCallbacks, render_library_panel};
use crate::persona_panel::{PersonaPanelCallbacks, PersonaPanelProps, render_persona_panel};
use crate::primitives::{ButtonTone, ui_button};
use crate::theme::{ThemeColors, apply_font_role};
use crate::typography::FontManager;

impl ChatWorkspaceView {
    /// Renders the right-hand single-slot Inspector Studio (`390px`) for `pane`.
    pub(crate) fn render_inspector_studio(
        &self,
        pane: InspectorPane,
        hb_snap: &HeartbeatDiagnostics,
        theme: &ThemeColors,
        cx: &mut Context<Self>,
    ) -> Div {
        let header = div()
            .px_3()
            .py_2()
            .bg(theme.bg_sheet)
            .border_b_1()
            .border_color(theme.border)
            .flex()
            .items_center()
            .justify_between()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        apply_font_role(div(), &self.fonts, FontRole::Monospace)
                            .text_xs()
                            .font_weight(FontWeight::BOLD)
                            .text_color(theme.accent)
                            .child(pane.code()),
                    )
                    .child(
                        apply_font_role(div(), &self.fonts, FontRole::Headings)
                            .text_color(theme.text_primary)
                            .child(pane.title()),
                    ),
            )
            .child(
                ui_button("inspector-close-btn", "Close", ButtonTone::Ghost, theme).on_click(
                    cx.listener(|this, _, _, cx| {
                        this.active_inspector = None;
                        cx.notify();
                    }),
                ),
            );

        let body_content = match pane {
            InspectorPane::Threads => render_threads_pane(
                self.persona_name.as_str(),
                &self.conversations,
                self.active_conversation,
                &self.fonts,
                theme,
                cx,
            ),
            InspectorPane::Beacons => self.render_beacons_inspector(theme, cx),
            InspectorPane::Schedule => self.render_schedule_inspector(theme, cx),
            InspectorPane::Library => render_library_panel(
                &self.library_files,
                &self.fonts,
                theme,
                LibraryCallbacks {
                    on_ingest: |this: &mut Self, file_id, allow_declined| {
                        this.send_cmd(UiCommand::IngestLibraryFile {
                            file_id,
                            allow_declined,
                        });
                    },
                    on_defer: |this: &mut Self, file_id| {
                        this.send_cmd(UiCommand::DeferLibraryFile { file_id });
                    },
                    on_decline: |this: &mut Self, file_id| {
                        this.send_cmd(UiCommand::DeclineLibraryFile { file_id });
                    },
                    on_scan: |this: &mut Self| this.send_cmd(UiCommand::ScanLibraryNow),
                },
                cx,
            ),
            InspectorPane::Personas => {
                let next_idx = self.personas.len() + 1;
                render_persona_panel(
                    PersonaPanelProps {
                        personas: &self.personas,
                        active_persona: self.active_persona.as_ref(),
                        emotion: self.emotion.as_ref(),
                        fact_count: self.fact_count,
                        fonts: &self.fonts,
                        theme,
                    },
                    PersonaPanelCallbacks {
                        on_switch: |this: &mut Self, persona_id| {
                            this.send_cmd(UiCommand::SwitchPersona { persona_id });
                        },
                        on_create: move |this: &mut Self| {
                            this.send_cmd(UiCommand::CreatePersona {
                                name: format!("Persona {next_idx}"),
                                system_prompt: "You are a helpful, attentive companion.".to_owned(),
                                voice_provider: "system-neutral".to_owned(),
                                voice_id: "default".to_owned(),
                            });
                        },
                        on_update_voice: |this: &mut Self, persona| {
                            this.send_cmd(UiCommand::UpdatePersona(persona));
                        },
                        on_delete: |this: &mut Self, persona_id| {
                            this.send_cmd(UiCommand::DeletePersona { persona_id });
                        },
                    },
                    cx,
                )
            }
            InspectorPane::Diagnostics => render_diagnostics_panel(
                hb_snap,
                &self.fonts,
                self.gpu_specs.as_ref(),
                &self.platform_label,
                theme,
                cx,
                |this, cx| {
                    this.fonts.reload_in_gpui(cx);
                    this.send_cmd(UiCommand::RefreshEngine);
                    cx.notify();
                },
            ),
        };

        div()
            .w(px(390.0))
            .flex_shrink_0()
            .h_full()
            .bg(theme.bg_panel)
            .border_l_1()
            .border_color(theme.border)
            .flex()
            .flex_col()
            .child(header)
            .child(
                div()
                    .id("inspector-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p_3()
                    .child(body_content),
            )
    }

    fn render_beacons_inspector(&self, theme: &ThemeColors, cx: &mut Context<Self>) -> Div {
        let mut container = div().flex().flex_col().gap_3();
        container = container.child(render_beacon_drawer(
            BeaconDrawerProps {
                tab: self.beacon_tab,
                beacons: &self.beacons,
                show_settings: self.show_beacon_settings,
                focus_mode: self.quiet_config.focus_mode,
                fonts: &self.fonts,
                theme,
            },
            BeaconDrawerCallbacks {
                on_select_tab: |this: &mut Self, tab| {
                    this.beacon_tab = tab;
                },
                on_inspect: |this: &mut Self, src| match src {
                    SourceRef::CalendarEvent(_) => {
                        this.active_inspector = Some(InspectorPane::Schedule);
                        this.calendar_tab = CalendarTab::Agenda;
                    }
                    SourceRef::Task(_) => {
                        this.active_inspector = Some(InspectorPane::Schedule);
                        this.calendar_tab = CalendarTab::Tasks;
                    }
                    SourceRef::Routine(_) => {
                        this.active_inspector = Some(InspectorPane::Schedule);
                        this.calendar_tab = CalendarTab::Routines;
                    }
                    SourceRef::LibraryPanel => {
                        this.active_inspector = Some(InspectorPane::Library);
                    }
                    SourceRef::EmotionInspector(_) => {
                        this.active_inspector = Some(InspectorPane::Personas);
                    }
                    SourceRef::EngineSettings => {
                        this.active_inspector = Some(InspectorPane::Diagnostics);
                    }
                    SourceRef::ConversationMessage {
                        conversation_id, ..
                    } => {
                        this.send_cmd(UiCommand::SelectConversation { conversation_id });
                    }
                    SourceRef::None => {}
                },
                on_ask_persona: |this: &mut Self, b: &Beacon| {
                    let prompt = format!("[Beacon: {}] {}", b.title, b.summary);
                    if let Some(cid) = this.active_conversation {
                        this.send_cmd(UiCommand::SendMessage {
                            conversation_id: cid,
                            text: prompt,
                        });
                    } else {
                        this.composer.set_text(prompt);
                    }
                },
                on_acknowledge: |this: &mut Self, beacon_id| {
                    this.send_cmd(UiCommand::AcknowledgeBeacon { beacon_id });
                },
                on_snooze_until: |this: &mut Self, beacon_id, until: chrono::DateTime<Utc>| {
                    this.send_cmd(UiCommand::SnoozeBeacon {
                        beacon_id,
                        until_rfc3339: until.to_rfc3339(),
                    });
                },
                on_resolve: |this: &mut Self, beacon_id| {
                    this.send_cmd(UiCommand::ResolveBeacon {
                        beacon_id,
                        note: Some("resolved in UI".to_owned()),
                    });
                },
                on_dismiss: |this: &mut Self, beacon_id| {
                    this.send_cmd(UiCommand::DismissBeacon { beacon_id });
                },
                on_toggle_focus: |this: &mut Self| {
                    let next = !this.quiet_config.focus_mode;
                    this.quiet_config.focus_mode = next;
                    this.send_cmd(UiCommand::SetFocusMode(next));
                },
                on_toggle_settings: |this: &mut Self| {
                    this.show_beacon_settings = !this.show_beacon_settings;
                },
            },
            cx,
        ));

        if self.show_beacon_settings {
            container = container.child(render_beacon_settings(
                BeaconSettingsProps {
                    quiet_cfg: &self.quiet_config,
                    rules: &self.beacon_rules,
                    beacons: &self.beacons,
                    fonts: &self.fonts,
                    theme,
                },
                BeaconSettingsCallbacks {
                    on_update_quiet: |this: &mut Self, cfg: companion_core::QuietHoursConfig| {
                        this.quiet_config = cfg.clone();
                        this.send_cmd(UiCommand::UpdateQuietHours(cfg));
                    },
                    on_update_rule: |this: &mut Self, rule: companion_core::BeaconRule| {
                        this.send_cmd(UiCommand::UpdateBeaconRule(rule));
                    },
                },
                cx,
            ));
        }

        container
    }

    fn render_schedule_inspector(&self, theme: &ThemeColors, cx: &mut Context<Self>) -> Div {
        render_calendar_panel(
            CalendarPanelProps {
                active_tab: self.calendar_tab,
                draft_priority: self.draft_task_priority,
                draft_timezone: &self.draft_timezone,
                events: &self.calendar_events,
                tasks: &self.calendar_tasks,
                routines: &self.calendar_routines,
                fonts: &self.fonts,
                theme,
            },
            CalendarCallbacks {
                on_select_tab: |this: &mut Self, tab| {
                    this.calendar_tab = tab;
                },
                on_toggle_task: |this: &mut Self, task_id, status| {
                    this.send_cmd(UiCommand::SetTaskStatus { task_id, status });
                },
                on_toggle_event: |this: &mut Self, event_id, status| {
                    this.send_cmd(UiCommand::SetEventStatus { event_id, status });
                },
                on_delete_event: |this: &mut Self, event_id| {
                    this.send_cmd(UiCommand::DeleteEvent { event_id });
                },
                on_delete_task: |this: &mut Self, task_id| {
                    this.send_cmd(UiCommand::DeleteTask { task_id });
                },
                on_cycle_priority: |this: &mut Self| {
                    this.draft_task_priority = match this.draft_task_priority {
                        TaskPriority::Low => TaskPriority::Medium,
                        TaskPriority::Medium => TaskPriority::High,
                        TaskPriority::High => TaskPriority::Critical,
                        TaskPriority::Critical => TaskPriority::Low,
                    };
                },
                on_cycle_timezone: |this: &mut Self| {
                    this.draft_timezone = match this.draft_timezone.as_str() {
                        "UTC" => "America/New_York".to_owned(),
                        "America/New_York" => "Europe/London".to_owned(),
                        _ => "UTC".to_owned(),
                    };
                },
                on_create_event: |this: &mut Self, timezone| {
                    let start = Utc::now() + Duration::hours(1);
                    let end = start + Duration::hours(1);
                    this.send_cmd(UiCommand::CreateEvent {
                        title: "Scheduled Event".to_owned(),
                        starts_at_rfc3339: start.to_rfc3339(),
                        ends_at_rfc3339: end.to_rfc3339(),
                        timezone,
                        rrule: None,
                    });
                },
                on_create_task: |this: &mut Self, priority| {
                    let due = Utc::now() + Duration::days(1);
                    this.send_cmd(UiCommand::CreateTask {
                        title: "Follow-up Task".to_owned(),
                        priority,
                        due_at_rfc3339: Some(due.to_rfc3339()),
                    });
                },
                on_create_routine: |this: &mut Self, timezone, target_kind| {
                    this.send_cmd(UiCommand::CreateRoutine {
                        title: "Daily Review".to_owned(),
                        timezone,
                        rrule: "FREQ=DAILY;INTERVAL=1".to_owned(),
                        target_kind,
                    });
                },
                on_refresh: |this: &mut Self| this.send_cmd(UiCommand::RefreshCalendar),
            },
            cx,
        )
    }
}

fn render_threads_pane(
    persona_name: &str,
    conversations: &[ConversationRecord],
    active_conversation: Option<ConversationId>,
    fonts: &FontManager,
    theme: &ThemeColors,
    cx: &mut Context<ChatWorkspaceView>,
) -> Div {
    let header = div()
        .flex()
        .items_center()
        .justify_between()
        .pb_2()
        .border_b_1()
        .border_color(theme.border)
        .child(
            apply_font_role(div(), fonts, FontRole::GeneralUi)
                .text_xs()
                .text_color(theme.text_muted)
                .child(format!("{persona_name} · {} threads", conversations.len())),
        )
        .child(
            ui_button("new-chat-btn", "+ New Thread", ButtonTone::Primary, theme).on_click(
                cx.listener(|this, _, _, cx| {
                    this.send_cmd(UiCommand::NewConversation);
                    cx.notify();
                }),
            ),
        );

    let mut list = div().flex().flex_col().gap_1p5();
    for conv in conversations {
        let cid = conv.id;
        let selected = active_conversation == Some(cid);
        list = list.child(
            div()
                .id(SharedString::from(format!("conv-{cid}")))
                .px_3()
                .py_2()
                .rounded_md()
                .border_1()
                .border_color(if selected { theme.accent } else { theme.border })
                .bg(if selected {
                    theme.bg_sheet
                } else {
                    theme.bg_card
                })
                .hover(|s| s.bg(theme.bg_sheet))
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.send_cmd(UiCommand::SelectConversation {
                        conversation_id: cid,
                    });
                    cx.notify();
                }))
                .child(
                    apply_font_role(div(), fonts, FontRole::GeneralUi)
                        .font_weight(if selected {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::NORMAL
                        })
                        .text_color(theme.text_primary)
                        .child(conv.title.clone()),
                ),
        );
    }

    div().flex().flex_col().gap_3().child(header).child(list)
}
