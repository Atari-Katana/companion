# Coding Specialist Proposal Review — Wave 4 (Round 1)

- **Reviewer:** `coding-specialist` (`a4f91da2-f562-44a4-b1f6-42e0e5ea7f16`)
- **Timestamp:** 2026-12-15T04:30:50Z
- **Proposals Reviewed:** `wave4-ui-composer-state.md` (rev 1), `wave4-ui-editors-layout.md` (rev 1)
- **Verdict:** `VOTE: REJECT`

## Blocking Objections
1. **`ISS-026` (`stage.rs` / `composer.rs`):** `stage.rs` calls `composer.handle_key_down`, not `take_submit_text()`. `handle_key_down` must take `can_submit: bool` (`!is_streaming && active_conversation.is_some()`) so Enter before hydration never clears `self.text`.
2. **`ISS-029` (`ui_tests.rs:448`):** Must explicitly align `ui_tests.rs:439-449` where `toggle_beacon_drawer()` now clears `toast_beacon`.
3. **`ISS-031` (`main.rs` / `runtime.rs` / `progress_window.rs`):** Add `main.rs` & `runtime.rs` (`start_with_config_path`) to §16 so `ReloadTypography` reads `--config PATH` via Tokio; remove sync `std::fs` font scan from `ProgressWindowView::new` and Diagnostics reload.
4. **Part B §16 & 500-Line Ceiling:** Add `view.rs`, `state.rs`, `lib.rs`, `layout/mod.rs` to Part B §16; use `UiEvent::ConversationsUpdated` instead of `Hydrated` for non-active/rename updates; make `threads_pane.rs` mandatory (`inspector.rs` 433L) and authorize optional `beacons/cards.rs` (`drawer.rs` 448L), `calendar/agenda.rs`, `persona/manager_conv.rs`; specify `UiTextInput` `on_mouse_down` `window.focus` + `cx.stop_propagation()` on `Escape`, and per-thread stream cancel on `DeleteConversation`.
