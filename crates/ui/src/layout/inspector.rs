//! Single-slot right-hand `390px` Inspector Studio rendering the active [`InspectorPane`].
//!
//! 1. Responsibility: Renders Threads, Beacons/Settings, Schedule, Library, Personas, or Diagnostics.
//! 2. Why it exists: Replaces multi-panel vertical stacking with a calm single-slot studio drawer.
//! 3. Architectural boundaries: Submodule over `ChatWorkspaceView` inside `crates/ui/src/layout`.
//! 4. Dependencies: `chrono`, `gpui`, `companion-{core,heartbeat}`, `crate::{beacons,calendar,chat,diagnostics,library_panel,persona_panel,primitives,theme}`.
//! 5. Relationships: Conditionally mounted on the right edge of `ChatWorkspaceView::render`.

use chrono::Utc;
use companion_core::{Beacon, FontRole, RoutineTargetKind, SourceRef, TaskPriority};
use companion_heartbeat::HeartbeatDiagnostics;
use gpui::{Context, Div, FontWeight, KeyDownEvent, Window, div, prelude::*, px};

use super::threads_pane::render_threads_pane;
use crate::beacons::{
    BeaconDrawerCallbacks, BeaconDrawerProps, BeaconSettingsCallbacks, BeaconSettingsProps,
    render_beacon_drawer, render_beacon_settings,
};
use crate::bridge::UiCommand;
use crate::calendar::editors::{
    build_create_event_cmd, build_create_routine_cmd, build_create_task_cmd,
};
use crate::calendar::{
    CalendarCallbacks, CalendarInputCallbacks, CalendarInputField, CalendarPanelProps, CalendarTab,
    render_calendar_panel,
};
use crate::chat::view::ChatWorkspaceView;
use crate::diagnostics::render_diagnostics_panel;
use crate::layout::InspectorPane;
use crate::library_panel::{LibraryCallbacks, render_library_panel};
use crate::persona_panel::{
    PersonaInputField, PersonaPanelCallbacks, PersonaPanelProps, render_persona_panel,
};
use crate::primitives::{ButtonTone, ui_button};
use crate::text_edit::TextKeyOutcome;
use crate::theme::{ThemeColors, apply_font_role};

impl ChatWorkspaceView {
    /// Renders the right-hand single-slot Inspector Studio (`390px`) for `pane`.
    pub(crate) fn render_inspector_studio(
        &self,
        pane: InspectorPane,
        hb_snap: &HeartbeatDiagnostics,
        theme: &ThemeColors,
        window: &Window,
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
            .gap_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .min_w_0()
                    .child(
                        apply_font_role(div(), &self.fonts, FontRole::Monospace)
                            .text_xs()
                            .font_weight(FontWeight::BOLD)
                            .text_color(theme.accent)
                            .child(pane.code()),
                    )
                    .child(
                        apply_font_role(div(), &self.fonts, FontRole::Headings)
                            .min_w_0()
                            .text_color(theme.text_primary)
                            .child(pane.title()),
                    ),
            )
            .child(
                ui_button("inspector-close-btn", "Close", ButtonTone::Ghost, theme).on_click(
                    cx.listener(|this, _, _, cx| {
                        this.set_inspector(None);
                        cx.notify();
                    }),
                ),
            );

        let body_content = match pane {
            InspectorPane::Threads => render_threads_pane(self, theme, window, cx),
            InspectorPane::Beacons => self.render_beacons_inspector(theme, cx),
            InspectorPane::Schedule => self.render_schedule_inspector(theme, window, cx),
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
            InspectorPane::Personas => self.render_personas_inspector(theme, window, cx),
            InspectorPane::Diagnostics => render_diagnostics_panel(
                hb_snap,
                &self.fonts,
                self.gpu_specs.as_ref(),
                &self.platform_label,
                theme,
                cx,
                |this, cx| {
                    this.send_cmd(UiCommand::ReloadTypography);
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

    fn render_personas_inspector(
        &self,
        theme: &ThemeColors,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        render_persona_panel(
            PersonaPanelProps {
                personas: &self.personas,
                active_persona: self.active_persona.as_ref(),
                emotion: self.emotion.as_ref(),
                fact_count: self.fact_count,
                pending_delete: self.pending_delete_persona,
                name_input: &self.persona_name_input,
                prompt_input: &self.persona_prompt_input,
                voice_provider_input: &self.persona_voice_provider_input,
                voice_id_input: &self.persona_voice_id_input,
                window,
                fonts: &self.fonts,
                theme,
            },
            PersonaPanelCallbacks {
                on_switch: |this: &mut Self, persona_id| {
                    this.pending_delete_persona = None;
                    this.send_cmd(UiCommand::SwitchPersona { persona_id });
                },
                on_create: Self::submit_create_persona,
                on_save_active: Self::submit_save_active_persona,
                on_update_voice: |this: &mut Self, p| this.send_cmd(UiCommand::UpdatePersona(p)),
                on_speak_sample: |this: &mut Self, text| {
                    this.send_cmd(UiCommand::SpeakText { text })
                },
                on_request_delete: |this: &mut Self, pid| this.pending_delete_persona = Some(pid),
                on_confirm_delete: |this: &mut Self, persona_id| {
                    this.pending_delete_persona = None;
                    this.send_cmd(UiCommand::DeletePersona { persona_id });
                },
                on_cancel_delete: |this: &mut Self| this.pending_delete_persona = None,
                on_focus_input: Self::focus_persona_input,
                on_key_input: Self::key_persona_input,
            },
            cx,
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
                is_streaming: self.is_streaming(),
                fonts: &self.fonts,
                theme,
            },
            BeaconDrawerCallbacks {
                on_select_tab: |this: &mut Self, tab| this.beacon_tab = tab,
                on_inspect: Self::inspect_beacon_source,
                on_ask_persona: Self::ask_persona_about_beacon,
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
                on_refresh: |this: &mut Self| this.send_cmd(UiCommand::RefreshBeacons),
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

    fn render_schedule_inspector(
        &self,
        theme: &ThemeColors,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        render_calendar_panel(
            CalendarPanelProps {
                active_tab: self.calendar_tab,
                draft_priority: self.draft_task_priority,
                draft_timezone: &self.draft_timezone,
                title_input: &self.cal_title_input,
                when_input: &self.cal_when_input,
                rrule_input: &self.cal_rrule_input,
                window,
                events: &self.calendar_events,
                tasks: &self.calendar_tasks,
                routines: &self.calendar_routines,
                fonts: &self.fonts,
                theme,
            },
            CalendarCallbacks {
                on_select_tab: |this: &mut Self, tab| this.calendar_tab = tab,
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
                on_toggle_routine: |this: &mut Self, routine_id, active| {
                    this.send_cmd(UiCommand::ToggleRoutineActive { routine_id, active });
                },
                on_delete_routine: |this: &mut Self, routine_id| {
                    this.send_cmd(UiCommand::DeleteRoutine { routine_id });
                },
                on_cycle_priority: Self::cycle_draft_priority,
                on_cycle_timezone: Self::cycle_draft_timezone,
                on_create_event: Self::submit_create_event,
                on_create_task: Self::submit_create_task,
                on_create_routine: Self::submit_create_routine,
                on_refresh: |this: &mut Self| this.send_cmd(UiCommand::RefreshCalendar),
            },
            CalendarInputCallbacks {
                on_focus_input: Self::focus_cal_input,
                on_key_input: Self::key_cal_input,
            },
            cx,
        )
    }

    fn inspect_beacon_source(&mut self, src: SourceRef) {
        match src {
            SourceRef::CalendarEvent(_) => {
                self.set_inspector(Some(InspectorPane::Schedule));
                self.calendar_tab = CalendarTab::Agenda;
            }
            SourceRef::Task(_) => {
                self.set_inspector(Some(InspectorPane::Schedule));
                self.calendar_tab = CalendarTab::Tasks;
            }
            SourceRef::Routine(_) => {
                self.set_inspector(Some(InspectorPane::Schedule));
                self.calendar_tab = CalendarTab::Routines;
            }
            SourceRef::LibraryPanel => self.set_inspector(Some(InspectorPane::Library)),
            SourceRef::EmotionInspector(_) => self.set_inspector(Some(InspectorPane::Personas)),
            SourceRef::EngineSettings => self.set_inspector(Some(InspectorPane::Diagnostics)),
            SourceRef::ConversationMessage {
                conversation_id, ..
            } => {
                self.send_cmd(UiCommand::SelectConversation { conversation_id });
            }
            SourceRef::None => {}
        }
    }

    fn ask_persona_about_beacon(&mut self, b: &Beacon) {
        let prompt = format!("[Beacon: {}] {}", b.title, b.summary);
        if self.is_streaming() {
            self.composer.set_text(prompt);
            self.action_banner_error =
                Some("Stream in progress; beacon prompt staged in composer.".to_owned());
        } else if let Some(cid) = self.active_conversation {
            self.send_cmd(UiCommand::SendMessage {
                conversation_id: cid,
                text: prompt,
            });
        } else {
            self.composer.set_text(prompt);
        }
    }

    fn focus_persona_input(&mut self, field: PersonaInputField, win: &mut Window) {
        let fh = match field {
            PersonaInputField::Name => self.persona_name_input.focus_handle(),
            PersonaInputField::Prompt => self.persona_prompt_input.focus_handle(),
            PersonaInputField::VoiceProvider => self.persona_voice_provider_input.focus_handle(),
            PersonaInputField::VoiceId => self.persona_voice_id_input.focus_handle(),
        };
        win.focus(fh);
    }

    fn key_persona_input(
        &mut self,
        field: PersonaInputField,
        ev: &KeyDownEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let input = match field {
            PersonaInputField::Name => &mut self.persona_name_input,
            PersonaInputField::Prompt => &mut self.persona_prompt_input,
            PersonaInputField::VoiceProvider => &mut self.persona_voice_provider_input,
            PersonaInputField::VoiceId => &mut self.persona_voice_id_input,
        };
        if input.handle_key_down(ev, cx) == TextKeyOutcome::Cancel {
            cx.stop_propagation();
        }
        cx.notify();
    }

    fn focus_cal_input(&mut self, field: CalendarInputField, win: &mut Window) {
        let fh = match field {
            CalendarInputField::Title => self.cal_title_input.focus_handle(),
            CalendarInputField::When => self.cal_when_input.focus_handle(),
            CalendarInputField::Rrule => self.cal_rrule_input.focus_handle(),
        };
        win.focus(fh);
    }

    fn key_cal_input(
        &mut self,
        field: CalendarInputField,
        ev: &KeyDownEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let input = match field {
            CalendarInputField::Title => &mut self.cal_title_input,
            CalendarInputField::When => &mut self.cal_when_input,
            CalendarInputField::Rrule => &mut self.cal_rrule_input,
        };
        if input.handle_key_down(ev, cx) == TextKeyOutcome::Cancel {
            cx.stop_propagation();
        }
        cx.notify();
    }

    fn cycle_draft_priority(&mut self) {
        self.draft_task_priority = match self.draft_task_priority {
            TaskPriority::Low => TaskPriority::Medium,
            TaskPriority::Medium => TaskPriority::High,
            TaskPriority::High => TaskPriority::Critical,
            TaskPriority::Critical => TaskPriority::Low,
        };
    }

    fn cycle_draft_timezone(&mut self) {
        self.draft_timezone = match self.draft_timezone.as_str() {
            "UTC" => "America/New_York".to_owned(),
            "America/New_York" => "Europe/London".to_owned(),
            _ => "UTC".to_owned(),
        };
    }

    fn submit_create_event(&mut self, timezone: String) {
        match build_create_event_cmd(
            self.cal_title_input.text(),
            self.cal_when_input.text(),
            self.cal_rrule_input.text(),
            timezone,
            Utc::now(),
        ) {
            Ok(cmd) => {
                self.action_banner_error = None;
                self.send_cmd(cmd);
                self.cal_title_input.clear();
            }
            Err(err) => self.action_banner_error = Some(err),
        }
    }

    fn submit_create_task(&mut self, priority: TaskPriority) {
        match build_create_task_cmd(
            self.cal_title_input.text(),
            self.cal_when_input.text(),
            priority,
            Utc::now(),
        ) {
            Ok(cmd) => {
                self.action_banner_error = None;
                self.send_cmd(cmd);
                self.cal_title_input.clear();
            }
            Err(err) => self.action_banner_error = Some(err),
        }
    }

    fn submit_create_routine(&mut self, timezone: String, target_kind: RoutineTargetKind) {
        let cmd = build_create_routine_cmd(
            self.cal_title_input.text(),
            self.cal_rrule_input.text(),
            timezone,
            target_kind,
        );
        self.action_banner_error = None;
        self.send_cmd(cmd);
        self.cal_title_input.clear();
    }
}
