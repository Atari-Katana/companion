//! Upper collapsible panel orchestrator extracted from `ChatWorkspaceView::render`.
//!
//! 1. Responsibility: Renders active top panels (Library prompts/drawer, Calendar, Personas, Diagnostics).
//! 2. Why it exists: Keeps `crates/ui/src/chat/view.rs` concise and well under the 500-line ceiling.
//! 3. Architectural boundaries: Internal UI helper module over `ChatWorkspaceView`.
//! 4. Dependencies: `chrono`, `gpui`, `dreadnought-{core,heartbeat}`, `crate::{calendar,diagnostics,library_panel,persona_panel,theme}`.
//! 5. Relationships: Called in `crates/ui/src/chat/view.rs::render`.

use chrono::{Duration, Utc};
use dreadnought_core::{Beacon, LibraryFileRecord, SourceRef, TaskPriority};
use dreadnought_heartbeat::HeartbeatDiagnostics;
use gpui::{Context, Div, ParentElement};

use crate::beacons::{
    BeaconDrawerCallbacks, BeaconDrawerProps, BeaconSettingsCallbacks, BeaconSettingsProps,
    render_beacon_drawer, render_beacon_settings, render_beacon_toast,
};
use crate::bridge::UiCommand;
use crate::calendar::{CalendarCallbacks, CalendarPanelProps, CalendarTab, render_calendar_panel};
use crate::chat::view::ChatWorkspaceView;
use crate::diagnostics::render_diagnostics_panel;
use crate::library_panel::{LibraryCallbacks, render_library_panel, render_new_files_banner};
use crate::persona_panel::{PersonaPanelCallbacks, PersonaPanelProps, render_persona_panel};
use crate::theme::ThemeColors;

impl ChatWorkspaceView {
    pub(super) fn append_active_panels(
        &self,
        mut main_col: Div,
        new_lib_files: &[&LibraryFileRecord],
        hb_snap: &HeartbeatDiagnostics,
        theme: &ThemeColors,
        cx: &mut Context<Self>,
    ) -> Div {
        if !new_lib_files.is_empty() {
            main_col = main_col.child(render_new_files_banner(
                new_lib_files,
                &self.fonts,
                theme,
                cx,
                |this: &mut Self, file_id| {
                    this.send_cmd(UiCommand::IngestLibraryFile {
                        file_id,
                        allow_declined: false,
                    });
                },
                |this: &mut Self, file_id| this.send_cmd(UiCommand::DeferLibraryFile { file_id }),
                |this: &mut Self, file_id| this.send_cmd(UiCommand::DeclineLibraryFile { file_id }),
            ));
        }

        if self.show_library {
            main_col = main_col.child(render_library_panel(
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
            ));
        }

        if self.show_calendar {
            main_col = main_col.child(render_calendar_panel(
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
            ));
        }

        if self.show_personas {
            let next_idx = self.personas.len() + 1;
            main_col = main_col.child(render_persona_panel(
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
            ));
        }

        if self.show_diagnostics {
            main_col = main_col.child(render_diagnostics_panel(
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
            ));
        }

        if let Some(ref toast) = self.toast_beacon
            && !self.show_beacons
        {
            main_col = main_col.child(render_beacon_toast(
                toast,
                &self.fonts,
                theme,
                cx,
                |this: &mut Self| {
                    this.show_beacons = true;
                    this.beacon_pulse = false;
                },
                |this: &mut Self, _| {
                    this.toast_beacon = None;
                },
            ));
        }

        if self.show_beacons {
            main_col = main_col.child(render_beacon_drawer(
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
                            this.show_calendar = true;
                            this.calendar_tab = CalendarTab::Agenda;
                        }
                        SourceRef::Task(_) => {
                            this.show_calendar = true;
                            this.calendar_tab = CalendarTab::Tasks;
                        }
                        SourceRef::Routine(_) => {
                            this.show_calendar = true;
                            this.calendar_tab = CalendarTab::Routines;
                        }
                        SourceRef::LibraryPanel => this.show_library = true,
                        SourceRef::EmotionInspector(_) => this.show_personas = true,
                        SourceRef::EngineSettings => this.show_diagnostics = true,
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
                main_col = main_col.child(render_beacon_settings(
                    BeaconSettingsProps {
                        quiet_cfg: &self.quiet_config,
                        rules: &self.beacon_rules,
                        beacons: &self.beacons,
                        fonts: &self.fonts,
                        theme,
                    },
                    BeaconSettingsCallbacks {
                        on_update_quiet:
                            |this: &mut Self, cfg: dreadnought_core::QuietHoursConfig| {
                                this.quiet_config = cfg.clone();
                                this.send_cmd(UiCommand::UpdateQuietHours(cfg));
                            },
                        on_update_rule: |this: &mut Self, rule: dreadnought_core::BeaconRule| {
                            this.send_cmd(UiCommand::UpdateBeaconRule(rule));
                        },
                    },
                    cx,
                ));
            }
        }

        main_col
    }
}
