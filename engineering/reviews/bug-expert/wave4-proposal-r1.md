# Programming Bug Expert Proposal Review — Wave 4 (Round 1)

- **Reviewer:** `programming-bug-expert` (`25f8feca-64f8-4c88-9ccf-527dc855c7bd`)
- **Timestamp:** 2026-12-15T04:32:10Z
- **Proposals Reviewed:** `wave4-ui-composer-state.md` (rev 1), `wave4-ui-editors-layout.md` (rev 1)
- **Verdict:** `VOTE: REJECT`

## Blocking Objections
1. **`Hydrated` Clobbering Active Stream (`ISS-028` + `ISS-029`):** Emitting `Hydrated` on `RenameConversation` or non-active `DeleteConversation` erases live `MessageStatus::Streaming` tokens and clears `verify_stages`/`tool_executions`. Must add `UiEvent::ConversationsUpdated` for rename/non-active delete, and guard `Hydrated` on `same_conv`.
2. **`CalendarTab::Day` Timezone & Midnight Bug (`ISS-028`):** Mixing `Local::now().date_naive()` with `e.timezone` drops events near midnight/other TZs and includes `00:00` ended events. Compute `[today_start_utc, today_end_utc)` from `Local::now().date_naive()` with `.earliest()` and format times in `e.timezone`.
3. **Backend CRUD Ownership, Active Stream Cancel & Routine Cleanup (`ISS-028`):** Scope `ChatRepository::delete_conversation` and `rename_conversation` by `persona_id` + check `rows_affected() == 0`; `PersonaManager::delete_conversation` holds `switch_lock` and only switches/creates `"General"` if needed; `commands.rs` cancels only `active_streams.remove(&conversation_id)`; `delete_routine` transactionally nulls `calendar_events.routine_id` and `tasks.routine_id` before deleting routine and checks `rows_affected() == 0` -> `NotFound`.
4. **`FontManager::reload_in_gpui(&mut self, cx: &mut App)` (`ISS-031`):** `gpui::Global` mutation requires `&mut App` (not `&App`); update signature & §16, key `RegisteredUserFonts` by `(u64, usize)`, and use `tokio::fs::read_to_string`.
5. **Non-blocking guardrails:** Modifier guard in `TextBuffer::handle_key_down`, `Escape` `stop_propagation()`, `focus_handle.is_focused(window)`, single-line paste newline strip, bounded relative offsets (`TimeDelta::try_*`), and `pulldown-cmark` `TableHead` direct `TableCell` + `Vec<ActiveListItem>` stack.
