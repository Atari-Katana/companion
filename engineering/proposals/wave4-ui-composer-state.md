# Wave 4 Proposal & Implementation Contract (Part A): Composer, State Isolation, Markdown & UI Polish (`ISS-026`, `ISS-029`, `ISS-030`, `ISS-031`)

Companion document: [wave4-ui-editors-layout.md](file:///home/davidjackson/companion/engineering/proposals/wave4-ui-editors-layout.md) (`ISS-027`, `ISS-028`).
Pre-fix reproduction log: [wave4.md](file:///home/davidjackson/companion/engineering/verification/reproduction/wave4.md).

## 1. Issue IDs & Metadata
| ID | Wave | Sev | Priority | Confidence | Subsystem |
|---|---|---|---|---|---|
| `ISS-026` | W4 | HIGH | P1 | CONFIRMED | `ui` / `app` |
| `ISS-029` | W4 | HIGH | P1 | CONFIRMED | `ui` |
| `ISS-030` | W4 | HIGH | P1 | CONFIRMED | `ui` |
| `ISS-031` | W4 | MED | P2 | CONFIRMED | `ui` / `app` |

## 2. Executive Summary & Scope
Fixes composer launch focus, mid-text cursor editing, height bounds, and pre-hydration draft preservation (`ISS-026`), state isolation across `UiEvent`s (`Hydrated`, additive `ConversationsUpdated`, split error banners) and local `cx.notify()` updates (`ISS-029`), structured CommonMark/GFM tables, nested lists, multi-paragraph blockquotes, visible link URLs, ordered numbering, and code-block overflow/copy feedback (`ISS-030`), and progress-window close handling, cancel feedback, contrast, truncation indicators, font deduplication/case-insensitive matching/async config reload, and dropped-command logging (`ISS-031`). Every file stays `<= 500` lines.

## 3. Root Cause Analysis (RCA)
- **`ISS-026` (`crates/app/src/gui.rs`, `crates/ui/src/chat/{composer.rs, stage.rs, view.rs}`)**:
  1. `gui.rs:46-72` never calls `window.focus(&fh)` after constructing `ChatWorkspaceView`.
  2. `ChatComposer` (`composer.rs:37-40, 80-173`) lacks `cursor_chars: usize` and `selected_all: bool`: `handle_key_down` only pushes/pops at the end, lacks `Left`/`Right`/`Home`/`End`/`Delete`/`Ctrl+Backspace`/`Ctrl+A`/`Ctrl+C`, submits on `Ctrl+Enter`/`Alt+Enter`, lacks Shift uppercase fallback, checks neither `Control/Platform/Alt` uniformly before printable fallback nor `is_focused(window)` for border/caret, and omits `.max_h(px(160.0)).overflow_y_scroll()`.
  3. `stage.rs:362-371` and `view.rs:196-204` call `take_submit_text()` **before** verifying `active_conversation.is_some()`, wiping the draft if submitted pre-hydration.
- **`ISS-029` (`crates/ui/src/chat/{view.rs, state.rs}`, `crates/ui/src/calendar/{mod.rs, editors.rs}`)**:
  1. Single `banner_error: Option<String>` (`view.rs:69`, `state.rs:83, 99-102`) is cleared wholesale by `EngineStatus { state: Healthy }`, erasing unrelated stream/library/action errors.
  2. `EngineStatus` (`state.rs:92-94`) leaves stale `engine_model` when `model_id.is_none()` and the engine becomes unhealthy.
  3. `Hydrated` (`state.rs:28-40`) clears only `tool_executions`, leaking `verify_reports`, `verify_stages`, `expanded_reasoning`, `expanded_verifications`, and `banner_error` on thread/persona switches, and does not clear composer drafts or `beacon_pulse` on persona switch; meanwhile, thread rename/non-active delete need a metadata-only event so live streams/tools are not wiped.
  4. `EmotionStateUpdated` (`state.rs:116-118`) overwrites `self.emotion` without checking `emotion.persona_id`.
  5. `VerificationReportReady` (`state.rs:136-138`) retains stale `verify_stages`; `ToolExecutionUpdated` (`L151-158`) inserts cards for non-present messages; `StreamReasoningDelta` (`L53-59`) omits `scroll_to_bottom()`; `BeaconsUpdated` (`L170-172`) sets `beacon_pulse = true` while `InspectorPane::Beacons` is open; `set_inspector(Some(Beacons))` (`L360-365`) keeps stale `toast_beacon`.
  6. `calendar/mod.rs:153` and `calendar/editors.rs:43, 51` omit `cx.notify()`.
- **`ISS-030` (`crates/ui/src/markdown.rs`)**:
  1. Enables `Options::ENABLE_TABLES` (`L46`) without handling `Tag::Table`/`TableHead`/`TableRow`/`TableCell`, mashing cells into `Paragraph("NameValueFoo42")`.
  2. Uses `bool in_list_item`/`in_blockquote` instead of a nested list stack (`pulldown-cmark` emits nested `Start(List)` and inner `Start(CodeBlock)` before outer `End(Item)`), drops `Tag::Link` `dest_url`, drops `Tag::List(Some(start))` numbering, and skips `End(TagEnd::Paragraph)` spacing in quotes/lists (`L109`).
  3. `CodeBlock` (`L263-268`) lacks horizontal overflow scrolling and visual `"Copied"` feedback.
- **`ISS-031` (`crates/app/src/{gui.rs, main.rs, runtime.rs, commands.rs}`, `crates/ui/src/{progress_window.rs, library_panel.rs, diagnostics.rs, chat/view.rs, typography/{mod,loader}.rs}`)**:
  1. `gui.rs:79-109` never clears `progress_win` when closed manually (`on_window_closed` / stale handle check).
  2. `progress_window.rs:142-148` lacks `"Cancelling..."` visual state.
  3. `library_panel.rs:82, 191` uses dark `theme.text_primary` on `theme.danger` for `"Decline"`; `L38` and `diagnostics.rs:110` truncate at 4 without `"+N more"`.
  4. `FontManager::reload_in_gpui` (`typography/mod.rs:53-67`) and `ProgressWindowView::new` (`progress_window.rs:34-35`) re-add duplicate font buffers to GPUI `TextSystem` without re-reading `config.toml`; `validate_font_bytes` (`loader.rs:84-94`) validates only face `0` of `.ttc` files; `resolve_family_with_fallbacks` (`L98-126`) is case-sensitive.
  5. `ChatWorkspaceView::send_cmd` (`view.rs:185-187`) swallows `cmd_tx.try_send` errors.

## 4. Supporting Evidence
All 10 pre-fix tests in `crates/ui/tests/repro_wave4_ui.rs` fail against baseline `cf8083d` ([wave4.md](file:///home/davidjackson/companion/engineering/verification/reproduction/wave4.md)).

## 5. Existing Behavior vs. Desired Behavior
| Issue | Existing Behavior | Desired Behavior |
|---|---|---|
| `ISS-026` | Unfocused launch; end-only edits; `Ctrl+Shift+B` or `Ctrl+Enter` leaks/submits; unbounded height; drops pre-hydration draft | Focused launch; shared `TextBuffer` cursor edits; `modifiers` guard + `can_submit: bool` param; `window: &Window` focus/caret; `max_h(160)+overflow_y_scroll`; draft preserved |
| `ISS-029` | Single `banner_error`; `Hydrated` leaks per-thread state & wipes streams on rename; unguarded emotion; `toast_beacon` lingers; missing `cx.notify()` | Split `engine_banner_error` / `action_banner_error`; `ConversationsUpdated` for rename/non-active delete; `same_conv` guard in `Hydrated`; emotion/tool guards; `cx.notify()` |
| `ISS-030` | Tables mashed; flat `bool` list/quote; links/numbering dropped; static `"Copy"` | Structured `Table`; `Vec<ActiveListItem>` stack (`TableHead` direct cells); multi-para spacing; URLs & numbering; `overflow_x_scroll` + `"Copied"` |
| `ISS-031` | Dead `progress_win` handle; no cancel label; dark Decline ink; silent truncation; duplicate sync font loads & case-sensitive match; silent `try_send` | `on_window_closed` cleanup; `"Cancelling..."`; `text_on_accent`; `"+N more"`; `reload_in_gpui(&mut self, cx: &mut App)` + `Global` dedup + async Tokio `config.toml`/font load; `tracing::warn!` |

## 6. Proposed Technical Correction
1. **`ISS-026` (`crates/ui/src/text_edit.rs`, `crates/ui/src/chat/{composer.rs, stage.rs, view.rs}`, `crates/app/src/gui.rs`)**:
   - Create `crates/ui/src/text_edit.rs` with `TextBuffer` (`text: String`, `cursor_chars: usize`, `selected_all: bool`) implementing `Left`, `Right`, `Home`, `End`, `Backspace`, `Delete`, `Ctrl+Backspace`, `Ctrl+A`, `Ctrl+C`, `Ctrl+V` (with `multiline: bool`: when `false`, strip `\r`/`\n` to spaces; when clipboard text is empty/non-text, preserve existing text even if `selected_all` is true), printable `key_char`, `space`, and Shift-uppercase single-char fallback. Guard printable/Shift fallback against `modifiers.control || modifiers.platform || modifiers.alt` so `Ctrl+Shift+B` never inserts `'B'`.
   - Update `ChatComposer::handle_key_down(&mut self, event: &KeyDownEvent, can_submit: bool, cx: &gpui::App) -> Option<ComposerAction>`: `stage.rs` passes `can_submit = !is_streaming && this.active_conversation.is_some()`. Plain `Enter` invokes `take_submit_text()` **only** when `can_submit` is `true` (preserving draft otherwise); `Ctrl+Enter` and `Alt+Enter` are ignored; `Shift+Enter` inserts `'\n'`. `view.rs::dispatch_submit_or_stop` checks `self.active_conversation.is_some()` **before** `take_submit_text()`.
   - Pass `window: &Window` into `render_center_stage` (and `render_inspector_studio`) so `ComposerProps` receives `is_focused: self.composer.focus_handle().is_focused(window)`: draw `theme.accent` focus border and caret `"|"` at `cursor_chars` only when focused, click-focus via `.on_mouse_down(MouseButton::Left, ...)`, and cap `#chat-composer-input` with `.max_h(px(160.0)).overflow_y_scroll()`.
   - In `gui.rs:70`: bind `let view = cx.new(...); let fh = view.read(cx).focus_handle(cx); window.focus(&fh); view`.
2. **`ISS-029` (`crates/ui/src/{bridge.rs, chat/{view.rs, state.rs, stage.rs}, calendar/{mod.rs, editors.rs}}`)**:
   - Split `banner_error` into `engine_banner_error: Option<String>` (mutated only by `EngineStatus`) and `action_banner_error: Option<String>` (mutated by `StreamError`/local actions). In `EngineStatus`, update `self.engine_model = model_id` whenever `model_id.is_some() || state != EngineHealthState::Healthy`.
   - Add `UiEvent::ConversationsUpdated { conversations: Vec<ConversationRecord>, active_conversation: ConversationId }` in `bridge.rs` (emitted by `RenameConversation` and non-active `DeleteConversation`) to update sidebar/title without touching messages, streams, stages, tools, or errors.
   - In `Hydrated`: compute `let same_conv = self.active_conversation == Some(active_conversation);`. When `!same_conv`, clear `verify_reports`, `verify_stages`, `expanded_reasoning`, `expanded_verifications`, `tool_executions`, and `action_banner_error`. When `same_conv` (e.g. auto-rename refresh), preserve any active `MessageStatus::Streaming` message's in-memory `content`/`reasoning_content`, `verify_stages`, `tool_executions`, and `action_banner_error`. On persona switch (`PersonasUpdated` when `active_persona.id` changes), clear `composer` draft (`set_text("")`) and `beacon_pulse = false`.
   - Guard `EmotionStateUpdated(em)` by `active_persona.id == em.persona_id`. Remove `verify_stages` entry in `VerificationReportReady`. Guard `ToolExecutionUpdated` by `self.messages.iter().any(|m| m.id == rec.message_id)`. Scroll to bottom on `StreamReasoningDelta`. Suppress `beacon_pulse` when `active_inspector == Some(InspectorPane::Beacons)`; clear `toast_beacon` when `InspectorPane::Beacons` opens or is active during `BeaconsUpdated`. Add `cx.notify()` in `calendar/mod.rs:153` and `calendar/editors.rs:43, 51`. Align `crates/ui/tests/ui_tests.rs:384` (add message before `ToolExecutionUpdated`) and `ui_tests.rs:439-449` (assert `toast_beacon().is_some()` before `toggle_beacon_drawer()` and `.is_none()` after).
3. **`ISS-030` (`crates/ui/src/markdown.rs`, `crates/ui/src/chat/{message_view.rs, view.rs, state.rs}`)**:
   - Add `MarkdownBlock::Table { headers: Vec<String>, rows: Vec<Vec<String>> }` and `MarkdownBlock::OrderedListItem { index: u64, depth: usize, text: String }` (preserving `ListItem(String)` for depth-0 unordered items).
   - Maintain `Vec<ActiveListItem>` (`kind`, `depth`, `pending_text`, `ordered_index`) so nested `Start(List)` or `Start(CodeBlock)` inside `Tag::Item` flushes outer `pending_text` as `ListItem`/`OrderedListItem` (never `Paragraph`). Handle `Tag::Table`, `Tag::TableHead` (populating `headers` directly from its `Tag::TableCell` children on `End(TagEnd::TableHead)`), `Tag::TableRow`, and `Tag::TableCell`. Join multi-paragraph quotes/items with `"\n\n"`, append `" (url)"` on `End(TagEnd::Link)` when `dest_url` differs from text, add `.min_w_0().overflow_x_scroll()` on code bodies, and track `copied_code_id: Option<String>` for `"Copied"` feedback.
4. **`ISS-031` (`crates/app/src/{gui.rs, main.rs, runtime.rs, commands.rs}`, `crates/ui/src/{bridge.rs, progress_window.rs, library_panel.rs, diagnostics.rs, chat/view.rs, typography/{mod,loader}.rs}`)**:
   - In `gui.rs`: hook `cx.on_window_closed` + check `handle.update(cx, ...).is_err()` to clear `progress_win` cleanly on manual close. In `progress_window.rs`: track `cancelling: HashSet<OperationId>` (`"Cancelling..."`), remove sync `fonts.reload_in_gpui(cx)` from `ProgressWindowView::new` (use `FontManager::from_config` + system font names without duplicating buffers).
   - In `library_panel.rs`: use `theme.text_on_accent` on `"Decline"` (`L82, L191`) and show `"+N more"` when `new_files.len() > 4`. In `diagnostics.rs`: show `"+N more font warnings"` when `warnings.len() > 4`.
   - In `typography/{loader,mod}.rs`: change `reload_in_gpui(&mut self, cx: &mut App)` and track `RegisteredUserFonts(HashSet<(u64, usize)>)` as a `gpui::Global` (hash + byte len) so identical buffers are never re-added; validate all faces `0..ttf_parser::fonts_in_collection(bytes).unwrap_or(1)` in `validate_font_bytes`; match families case-insensitively (`eq_ignore_ascii_case`) returning canonical cased family names.
   - Add `AppRuntime::start_with_config_path(config, config_path)` (preserving `AppRuntime::start`), `UiCommand::ReloadTypography`, and `UiEvent::TypographyUpdated { config, font_blobs, warnings }`: clicking `"Reload Fonts & Probe"` sends `ReloadTypography` + `RefreshEngine`; Tokio reads `config.toml` via `tokio::fs::read_to_string` and scans `fonts_dir` via `spawn_blocking`, then `ChatWorkspaceView` calls `self.fonts.apply_preloaded(config, font_blobs, warnings, cx)` without blocking GPUI. Log dropped `cmd_tx.try_send` errors in `view.rs::send_cmd` with `tracing::warn!`.

## 7. Affected Files, Functions & Line References
- `crates/ui/src/{text_edit.rs [new], bridge.rs, markdown.rs, progress_window.rs, library_panel.rs, diagnostics.rs}`
- `crates/ui/src/chat/{composer.rs, view.rs, state.rs, stage.rs, message_view.rs}`, `crates/ui/src/typography/{mod.rs, loader.rs}`, `crates/ui/src/calendar/{mod.rs, editors.rs}`
- `crates/app/src/{gui.rs, main.rs, runtime.rs, commands.rs}`

## 8. Architectural & Layering Implications
Preserves strict unidirectional DAG (`docs/architecture.md`), `#![deny(missing_docs)]`, `#![forbid(unsafe_code)]`, `<= 500` lines/file, and zero blocking I/O on GPUI thread.

## 9. Performance & Resource Implications
`RegisteredUserFonts` `Global` keyed by `(u64, usize)` prevents duplicate GPUI text-system memory allocations; async TOML/font reload keeps UI frames responsive.

## 10. Compatibility & Migration Implications
Zero SQLite migrations. `UiBridge` keeps its 5 fields. `AppRuntime::start`, `parse_markdown_blocks`, `render_markdown`, `FontManager::from_config`, and `ProgressWindowView::new` remain backward-compatible.

## 11. Regression Risks & Mitigations
- **Risk**: `ui_tests.rs:384` (missing `MessageAdded` before `ToolExecutionUpdated`) and `ui_tests.rs:448` (`toast_beacon` asserted `Some` after `toggle_beacon_drawer()`). **Mitigation**: Update both test assertions in Stage B per §16.
- **Risk**: `state.rs` (394L) or `runtime.rs` (431L) exceeding 500L. **Mitigation**: Share `text_edit.rs` and keep reload helper in `settings_store.rs` if needed.

## 12. Alternatives Considered & Rejections
1. **Mutating `FontManager` with `&App` instead of `&mut App`**: Rejected because `gpui::Global` registration requires `&mut App` and all callers have `&mut Context` / `&mut App`.
2. **Sync `std::fs` TOML reload on GPUI thread**: Rejected to preserve strict UI-thread non-blocking invariants.

## 13. Testing Methodology
Run `repro_wave4_ui` (10/10 pass) + Stage B tests covering `can_submit == false` draft retention, `Ctrl+Shift+B` non-insertion, `ConversationsUpdated` vs `Hydrated(same_conv)` stream preservation, `.ttc` multi-face rejection, `(hash, len)` font dedup, `ProgressWindowView` close/cancel state, and `"Copied"` feedback, plus `./scripts/verify.sh`.

## 14. Acceptance Criteria
1. All 10 `repro_wave4_ui` tests and Stage B acceptance tests pass.
2. Zero files `> 500` lines; `./scripts/verify.sh` passes 8/8 gates.

## 15. Rollback Strategy
Revert Stage B commit cleanly; zero database schema changes.

## 16. Explicit Implementation Contract
- **Permitted Modifications (Stage B)**: `crates/ui/src/{lib.rs, text_edit.rs [new], bridge.rs, markdown.rs, progress_window.rs, library_panel.rs, diagnostics.rs}`, `crates/ui/src/chat/{composer.rs, view.rs, state.rs, stage.rs, message_view.rs}`, `crates/ui/src/typography/{mod.rs, loader.rs}`, `crates/ui/src/calendar/{mod.rs, editors.rs}`, `crates/app/src/{gui.rs, main.rs, runtime.rs, commands.rs, settings_store.rs}`, `crates/ui/tests/ui_tests.rs` (`L384`, `L439-449`), plus Stage B tests in `crates/{ui,app}/tests/`.
- **Prohibited Modifications**: Do NOT change `UiBridge` fields, remove `AppRuntime::start`, or exceed `500` lines/file. Zero sync `config.toml`/font disk I/O on GPUI thread during reload.
- **Preserved Interfaces**: `ChatWorkspaceView::new`, `ProgressWindowView::new`, `parse_markdown_blocks`, `render_markdown`, `FontManager::from_config`, `AppRuntime::start`.
- **Tests That Must Pass**: `cargo test -p companion-ui --test repro_wave4_ui`, `cargo test -p companion-ui`, `cargo test -p companion`, and `./scripts/verify.sh`.

## 17. Sign-Off Checklist
- [ ] `ISS-026`, `ISS-029`, `ISS-030`, `ISS-031` implemented within §16 Contract
- [ ] All 10 `repro_wave4_ui` tests + Stage B acceptance tests pass
- [ ] Zero files `> 500` lines; `#![deny(missing_docs)]` and `#![forbid(unsafe_code)]` intact
- [ ] `./scripts/verify.sh` 8/8 gates pass
