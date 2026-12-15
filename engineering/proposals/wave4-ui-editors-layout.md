# Wave 4 Proposal & Implementation Contract (Part B): `390px` Inspector Layout & Interactive CRUD Editors (`ISS-027`, `ISS-028`)

Companion document: [wave4-ui-composer-state.md](file:///home/davidjackson/companion/engineering/proposals/wave4-ui-composer-state.md) (`ISS-026`, `ISS-029`, `ISS-030`, `ISS-031`).
Pre-fix reproduction log: [wave4.md](file:///home/davidjackson/companion/engineering/verification/reproduction/wave4.md).

## 1. Issue IDs & Metadata
| ID | Wave | Sev | Priority | Confidence | Subsystem |
|---|---|---|---|---|---|
| `ISS-027` | W4 | HIGH | P1 | CONFIRMED | `ui` |
| `ISS-028` | W4 | HIGH | P1 | CONFIRMED | `ui` / `storage` / `calendar` / `persona` / `app` |

## 2. Executive Summary & Scope
Eliminates every horizontal `390px` inspector clipping defect, nested `max_h_48` scroll trap, and missing `min_h_0()` flex constraint (`ISS-027`), introduces reusable `UiTextInput` (`crates/ui/src/text_input.rs`) over shared `TextBuffer` (`crates/ui/src/text_edit.rs`), replaces hardcoded template buttons with real interactive CRUD editors across Personas, Calendar/Tasks/Routines, Threads, and Beacon Rules/Quiet Hours, adds ownership-enforced backend CRUD (`DeleteRoutine`, `ToggleRoutineActive`, `RenameConversation`, `DeleteConversation`), wires `RefreshBeacons`, and fixes local-timezone `CalendarTab::Day` and task-inclusive `CalendarTab::Agenda` (`ISS-028`). Strictly `<= 500` lines per file.

## 3. Root Cause Analysis (RCA)
- **`ISS-027` (`crates/ui/src/{beacons/{drawer,settings}.rs, calendar/{mod,views}.rs, persona_panel.rs, diagnostics.rs, library_panel.rs, progress_window.rs}`)**:
  1. `layout/inspector.rs:157, 172` constrains inspector inner width to `366px`, while sub-panels place controls on single non-wrapping rows without `.flex_wrap()` or `.min_w_0()`: `beacons/drawer.rs:147-236` (4 tabs + Focus + Rules), `beacons/settings.rs:134-190` (rule row), `calendar/mod.rs:129, 195-205` (5 tabs), `calendar/views.rs:126-182, 249-304` (task/event rows), `persona_panel.rs:130-140, 185-222` (`+ New Persona`, `Toggle Voice Preset`), `diagnostics.rs:43-73` (`Reload Fonts & Probe`), and `library_panel.rs:198-253` (file actions).
  2. `calendar/views.rs:40` and `library_panel.rs:129` embed `.max_h_48().overflow_y_scroll()` inside `#inspector-scroll` (`inspector.rs:168-172`), creating nested scroll traps.
  3. `progress_window.rs:74-80` omits `.min_h_0()` on `#progress-ops-scroll`.
- **`ISS-028` (`crates/ui/src/*`, `crates/app/src/{commands.rs, commands_calendar.rs}`, `crates/calendar/src/service.rs`, `crates/persona/src/manager.rs`, `crates/storage/src/{repo_calendar.rs, repo_chat.rs}`)**:
  1. `crates/ui` lacks `UiTextInput`, causing `inspector.rs:124-130, 333-355` to emit hardcoded `"Persona {len+1}"` (collides after deletion), `"Scheduled Event"`, `"Follow-up Task"`, and `"Daily Review"` without user input, active persona editing, 2-step delete confirmation, thread rename/delete, or Quiet Hours/cooldown steppers.
  2. `UiCommand` lacks `DeleteRoutine`, `ToggleRoutineActive`, `RenameConversation`, and `DeleteConversation`; `ChatRepository` lacks persona-scoped `delete_conversation` / `rename_conversation_for_persona`, `PersonaManager` lacks `rename_conversation`/`delete_conversation`, and `CalendarRepository`/`CalendarService` lack `delete_routine`/`set_routine_active`.
  3. `beacons/drawer.rs` lacks `RefreshBeacons`, renders `Inspect` for `SourceRef::None` (`L267`), and `inspector.rs:221-231` sends `SendMessage` from `Ask Persona` even while `is_streaming()`.
  4. `calendar/views.rs:45-50` filters `CalendarTab::Day` via `Utc::now().date_naive()` rather than local-day half-open UTC bounds `[today_start_utc, today_end_utc)` and displays UTC instead of event/local timezone; `CalendarTab::Agenda` (`L77-88`) omits upcoming tasks.

## 4. Supporting Evidence
Confirmed by direct source inspection across `inspector.rs`, `drawer.rs`, `settings.rs`, `calendar/{mod,editors,views}.rs`, `persona_panel.rs`, `diagnostics.rs`, `library_panel.rs`, `progress_window.rs`, `repo_calendar.rs`, `repo_chat.rs`, `service.rs`, `manager.rs`, `commands.rs`, and `commands_calendar.rs`. Stage B adds automated GPUI `<= 390px` layout bounds and CRUD roundtrip tests.

## 5. Existing Behavior vs. Desired Behavior
| Area | Existing Behavior | Desired Behavior |
|---|---|---|
| `390px` Layout (`ISS-027`) | Clipped headers/tabs/buttons; nested `max_h_48` scrolls; missing `min_h_0()` | Stacked headers, `.flex_wrap()`, `.min_w_0()` across all 6 panes; no nested `max_h_48`; `.min_h_0()` on `progress-ops-scroll` |
| `UiTextInput` (`ISS-028`) | None; hardcoded templates | `UiTextInput` (`text_input.rs`) with `.track_focus()`, click-to-focus (`window.focus`), `Escape` `stop_propagation()`, single-line paste sanitization |
| Personas (`ISS-028`) | Hardcoded `"Persona N"`, immediate delete, voice-only toggle | Name/prompt/voice inputs, non-colliding fallback name, edit active persona, 2-step `Delete -> Confirm?` |
| Calendar (`ISS-028`) | Hardcoded titles/times; no routine pause/del; UTC Day; events-only Agenda | Title / bounded offset-or-RFC3339 / RRULE inputs; `DeleteRoutine` (nulls `routine_id` FKs in TX) + `ToggleRoutineActive`; DST-safe local `Day` + event-TZ format; task-inclusive `Agenda` |
| Threads (`ISS-028`) | Switch/Create only | Inline `RenameConversation` + `DeleteConversation` (`WHERE id = ? AND persona_id = ?`, per-thread stream cancel, `ConversationsUpdated` vs `Hydrated`) |
| Beacons (`ISS-028`) | No Refresh; Inspect on `None`; Ask mid-stream; fixed hours/cooldown | `RefreshBeacons` button; `-`/`+` Quiet Hours & `cooldown_secs` steppers + `quiet_hours_bypass`; hide `Inspect` on `None`; guard `Ask Persona` on `is_streaming()` |

## 6. Proposed Technical Correction
1. **`ISS-027` Layout & Scroll Fixes**:
   - `beacons/drawer.rs`: stack title + `Refresh`/`Focus`/`Rules` row (`.flex_wrap().gap_1p5()`) above `.flex().flex_wrap().gap_1()` tab bar; add `.flex_wrap()` + `.min_w_0()` on card headers and summaries.
   - `beacons/settings.rs`: render each rule as a 2-line card (`.min_w_0()` label line above `.flex_wrap()` control row).
   - `calendar/mod.rs` & `calendar/views.rs`: stack header above `.flex().flex_wrap().gap_1()` tabs; remove `.max_h_48().overflow_y_scroll()` from `calendar-tab-body`; add `.min_w_0()` + `.flex_wrap()` on rows.
   - `persona_panel.rs`, `diagnostics.rs`, `library_panel.rs`: add `.flex_wrap().gap_2()` and `.min_w_0()` on headers/rows/text; remove `.max_h_48().overflow_y_scroll()` from `library-files-list`.
   - `progress_window.rs:74`: add `.min_h_0()` to `progress-ops-scroll`.
2. **`ISS-028` Reusable `UiTextInput` & Interactive UI (`crates/ui/src/text_input.rs`, `chat/{view,state}.rs`, `layout/{inspector,threads_pane}.rs`)**:
   - Create `crates/ui/src/text_input.rs` wrapping `TextBuffer` (`text_edit.rs`, `multiline: false`), `id: SharedString`, `placeholder: String`, and `focus_handle: FocusHandle`. Render with `.track_focus(&self.focus_handle)` and `.on_mouse_down(MouseButton::Left, ...)` -> `window.focus(&self.focus_handle)`. Inside inline edit inputs (e.g. `renaming_conversation`), handle `Escape` with `cx.stop_propagation()` to cancel editing without closing the Inspector Studio (`view.rs:319`). Pass `window: &Window` into `render_inspector_studio` for live focus styling.
   - **Personas (`persona_panel.rs`)**: add `persona_name_input`, `persona_prompt_input`, `persona_voice_provider_input`, `persona_voice_id_input`, and `pending_delete_persona: Option<PersonaId>`. Provide `"Save Active"`, `"+ Create"`, non-colliding `"Persona {N}"` fallback, and `"Delete"` -> `"Confirm?"` / `"Cancel"`.
   - **Threads (`crates/ui/src/layout/threads_pane.rs` [mandatory split])**: extract Threads rendering out of `inspector.rs` (`433L`); add `thread_rename_input` + `renaming_conversation: Option<ConversationId>` with `"Rename"`/`"Save"`/`"Cancel"` and `"Del"` controls.
   - **Calendar (`calendar/{mod,editors,views}.rs`)**: add `cal_title_input`, `cal_when_input`, and `cal_rrule_input`. Parse `cal_when_input` as RFC 3339 or bounded relative offset (`+Nm`, `+Nh`, `+Nd` via `chrono::TimeDelta::try_*`, `1..=3650` days; invalid syntax surfaces `action_banner_error` without clearing input).
   - **Beacons (`beacons/{drawer,settings}.rs`, `inspector.rs`)**: add `"Refresh"` (`UiCommand::RefreshBeacons`), hide `"Inspect"` when `SourceRef::None`, and guard `"Ask Persona"` when `is_streaming()` (prefilling `composer.set_text(prompt)` without sending mid-stream). Add `-`/`+` hour steppers (`0..=23` wrap) for Quiet Hours `start_hour`/`end_hour`, `-60s`/`+60s` steppers (`0..=86_400`) for `cooldown_secs`, and `"Bypass:ON/OFF"` for `quiet_hours_bypass`.
3. **`ISS-028` Calendar `Day` Timezone & `Agenda` (`crates/ui/Cargo.toml`, `crates/ui/src/calendar/views.rs`)**:
   - Add `chrono-tz = { workspace = true }` to `crates/ui/Cargo.toml`.
   - In `CalendarTab::Day`: compute DST-safe user-local half-open UTC bounds `[today_start_utc, today_end_utc)` from `Local::now().date_naive()` using `.and_hms_opt(0, 0, 0)` + `Local.from_local_datetime(...).earliest()` (`today` and `today + 1d`, fallback `today_start_utc + Duration::hours(24)`). Include events satisfying `e.starts_at < today_end_utc && (e.ends_at > today_start_utc || (e.ends_at == e.starts_at && e.starts_at >= today_start_utc))`. Format event times converted to `e.timezone.parse::<chrono_tz::Tz>()` (fallback `Local`).
   - In `CalendarTab::Agenda`: include unfinished tasks (`status != Done && status != Cancelled`) alongside events. In `CalendarTab::Routines`: show `Active`/`Paused`, `"Pause"`/`"Resume"` (`ToggleRoutineActive`), and `"Del"` (`DeleteRoutine`).
4. **`ISS-028` Ownership-Enforced Backend CRUD (`storage`, `calendar`, `persona`, `app`, `ui/bridge.rs`)**:
   - `ChatRepository` (`repo_chat.rs`): preserve `rename_conversation`; add `rename_conversation_for_persona(persona_id, conversation_id, title)` and `delete_conversation(persona_id, conversation_id)` enforcing `WHERE id = ? AND persona_id = ?` and `rows_affected() == 0` -> `StorageError::InvalidOperation`.
   - `PersonaManager` (`manager.rs` + `manager_conv.rs`): hold `switch_lock`, verify ownership, create `"General"` only if 0 threads remain, switch `active_conversation` + update `conv_cursor_key(pid)` + `active_conversation_id` only if deleting the active thread.
   - `CalendarRepository` (`repo_calendar.rs` + `repo_calendar_codec.rs`): move `insert_event_tx`/`insert_task_tx` to `repo_calendar_codec.rs`; add transactional `delete_routine(id)` (`UPDATE calendar_events SET routine_id = NULL WHERE routine_id = ?1; UPDATE tasks SET routine_id = NULL WHERE routine_id = ?1; DELETE FROM routines WHERE id = ?1`) and `set_routine_active(id, active, now)`, checking `rows_affected() == 0` -> mapped to `CalendarError::NotFound` in `CalendarService`.
   - `crates/app/src/{commands.rs, commands_calendar.rs}`: wire `RenameConversation`, `DeleteConversation` (cancelling ONLY `active_streams.remove(&conversation_id)`, updating `active_conv_slot` if active changed, emitting `ConversationsUpdated` vs `Hydrated`), `DeleteRoutine`, and `ToggleRoutineActive`.

## 7. Affected Files, Functions & Line References
- `crates/ui/Cargo.toml`, `crates/ui/src/{lib.rs, bridge.rs, text_edit.rs [new], text_input.rs [new], persona_panel.rs, diagnostics.rs, library_panel.rs, progress_window.rs}`
- `crates/ui/src/beacons/{drawer.rs, settings.rs, cards.rs [opt]}`, `crates/ui/src/calendar/{mod.rs, editors.rs, views.rs, agenda.rs [opt]}`, `crates/ui/src/layout/{mod.rs, inspector.rs, threads_pane.rs [new]}`, `crates/ui/src/chat/{view.rs, state.rs}`
- `crates/storage/src/{repo_chat.rs, repo_calendar.rs, repo_calendar_codec.rs}`, `crates/persona/src/{manager.rs, manager_conv.rs [opt]}`, `crates/calendar/src/service.rs`, `crates/app/src/{commands.rs, commands_calendar.rs}`

## 8. Architectural & Layering Implications
Preserves strict unidirectional DAG (`docs/architecture.md`): `chrono-tz` adds zero `companion-*` cross-crate dependencies; `#![deny(missing_docs)]`, `#![forbid(unsafe_code)]`, and `<= 500` lines/file are maintained across all modules.

## 9. Performance & Resource Implications
Moving `threads_pane.rs` out of `inspector.rs` (433L) and `insert_*_tx` out of `repo_calendar.rs` (454L) keeps every file comfortably below 500 lines; removing nested `max_h_48` scrolls avoids double scroll layout passes.

## 10. Compatibility & Migration Implications
Zero SQLite migrations. Existing `UiCommand`, `ChatRepository::rename_conversation`, `CalendarService`, and `PersonaManager` methods remain backward-compatible.

## 11. Regression Risks & Mitigations
- **Risk**: `inspector.rs` (433L), `drawer.rs` (448L), or `manager.rs` (419L) exceeding 500L. **Mitigation**: Mandatory `layout/threads_pane.rs`, plus authorized splits `beacons/cards.rs`, `calendar/agenda.rs`, and `persona/manager_conv.rs`.
- **Risk**: `Escape` inside inline thread rename closing the Inspector Studio. **Mitigation**: Call `cx.stop_propagation()` in `UiTextInput` / inline edit `Escape` handler.

## 12. Alternatives Considered & Rejections
1. **Putting `TextBuffer`/`UiTextInput` inside `primitives.rs`**: Rejected to keep `primitives.rs` stateless and `text_edit.rs`/`text_input.rs` modular under 500 lines.
2. **Using `Hydrated` for thread rename/non-active delete**: Rejected because `Hydrated` replaces messages and disrupts live streams; additive `UiEvent::ConversationsUpdated` avoids flicker and stream loss.

## 13. Testing Methodology
Stage B adds GPUI `<= 390px` layout bounds checks, `UiTextInput` focus/`Escape`/single-line paste tests, relative-time bound validation, local-timezone DST-safe `Day` + task-inclusive `Agenda` tests, persona-scoped `delete_conversation` / `rename_conversation` / active-stream isolation tests, and `delete_routine` FK-nullification + `NotFound` tests, then runs `./scripts/verify.sh`.

## 14. Acceptance Criteria
1. All 6 inspector panes fit within `390px` with zero clipped controls or nested `max_h_48` traps.
2. All Persona, Calendar/Task/Routine, Thread, and Beacon CRUD flows work end-to-end with ownership/FK invariants.
3. Zero files `> 500` lines; `./scripts/verify.sh` passes 8/8 gates.

## 15. Rollback Strategy
Revert Stage B commit cleanly; all storage/service/UI additions require zero DB migrations.

## 16. Explicit Implementation Contract
- **Permitted Modifications (Stage B)**: `crates/ui/Cargo.toml`, `crates/ui/src/{lib.rs, bridge.rs, text_edit.rs [new], text_input.rs [new], persona_panel.rs, diagnostics.rs, library_panel.rs, progress_window.rs}`, `crates/ui/src/beacons/{drawer.rs, settings.rs, cards.rs [optional]}`, `crates/ui/src/calendar/{mod.rs, editors.rs, views.rs, agenda.rs [optional]}`, `crates/ui/src/layout/{mod.rs, inspector.rs, threads_pane.rs [new mandatory]}`, `crates/ui/src/chat/{view.rs, state.rs}`, `crates/storage/src/{repo_chat.rs, repo_calendar.rs, repo_calendar_codec.rs}`, `crates/persona/src/{manager.rs, manager_conv.rs [optional]}`, `crates/calendar/src/service.rs`, `crates/app/src/{commands.rs, commands_calendar.rs}`, plus Stage B tests in `crates/{storage,calendar,persona,ui,app}/tests/`.
- **Prohibited Modifications**: Do NOT modify `crates/storage/migrations/**`, put `TextBuffer`/`UiTextInput` into `primitives.rs`, drop ownership `WHERE persona_id = ?` checks, or exceed `500` lines/file.
- **Preserved Interfaces**: Existing `UiCommand`/`UiEvent` variants, `ChatRepository::rename_conversation`, `CalendarService`, and `PersonaManager` APIs.
- **Tests That Must Pass**: `cargo test -p companion-ui`, `cargo test -p companion-storage`, `cargo test -p companion-calendar`, `cargo test -p companion-persona`, `cargo test -p companion`, and `./scripts/verify.sh`.

## 17. Sign-Off Checklist
- [ ] `ISS-027` & `ISS-028` implemented within §16 Contract
- [ ] All Stage B layout, `UiTextInput`, and backend CRUD tests pass
- [ ] Zero files `> 500` lines; `#![deny(missing_docs)]` and `#![forbid(unsafe_code)]` intact
- [ ] `./scripts/verify.sh` 8/8 gates pass
