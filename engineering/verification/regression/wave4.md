# Wave 4 Independent Regression & Differential Verification Report (`ISS-026`..`ISS-031`)

- **Role:** Independent Verification Engineer (non-author)
- **Baseline Commit:** `cf8083d` (`fix(wave3): resolve calendar, beacons, migration 006, and app runtime defects (ISS-020..ISS-025)`)
- **Compared Against:** Working tree post-Wave 4 implementation (`git diff cf8083d -- crates/`)
- **Date (UTC):** `2026-12-15`
- **Proposals Audited:**
  - [wave4-ui-composer-state.md](file:///home/davidjackson/companion/engineering/proposals/wave4-ui-composer-state.md) (`ISS-026`, `ISS-029`, `ISS-030`, `ISS-031`)
  - [wave4-ui-editors-layout.md](file:///home/davidjackson/companion/engineering/proposals/wave4-ui-editors-layout.md) (`ISS-027`, `ISS-028`)

## 1. Pre-Fix Failure vs. Post-Fix Pass

- **Pre-fix baseline (`cf8083d`):** Recorded in [reproduction/wave4.md](file:///home/davidjackson/companion/engineering/verification/reproduction/wave4.md): `cargo test -p companion-ui --test repro_wave4_ui` failed `0 passed; 10 failed` (`ISS-026`, `ISS-029`, `ISS-030`, `ISS-031`), while `ISS-027` and `ISS-028` were confirmed via source inspection.
- **Post-fix working tree (`repro_wave4_ui`):** `10 passed; 0 failed` (`0.04s`).
- **Post-fix Wave 4 acceptance suites:**
  - `companion-ui` (`acceptance_wave4_ui`): `7 passed; 0 failed` (`0.05s`)
  - `companion` (`acceptance_wave4_app`): `3 passed; 0 failed` (`0.05s`)
  - `companion-ui` total: `28 passed; 0 failed` (`3` lib + `7` `acceptance_wave4_ui` + `10` `repro_wave4_ui` + `6` `ui_tests` + `2` `workbench_tests`)
  - `companion-storage`: `14 passed; 0 failed` (`2` `acceptance_wave3_storage` + `4` `persistence_tests` + `8` `repro_wave1_tests`)
  - `companion-calendar`: `8 passed; 0 failed` (`3` `calendar_tests` + `5` `repro_wave3_calendar`)
  - `companion-persona`: Note — during the initial parallel Wave 4 test batch (`task-9`), `repro_iss002_self_switch_does_not_deadlock_under_tick_contention` (an untouched Wave 1 test with a `Duration::from_secs(2)` wall-clock timeout) hit the 2s deadline under compile/test CPU contention (`6 passed; 1 failed` in `2.03s`). On subsequent standalone run (`7 passed; 0 failed` in `1.38s`) and inside both `./scripts/verify.sh` runs (`7 passed; 0 failed` in `1.84s` pre-mutation; post-revert run recorded below), all 7 tests passed.

## 2. §16 Implementation Contract Compliance Audit

| Contract Check | Observed Result | Evidence |
|---|---|---|
| `crates/storage/migrations/**` untouched | PASS (`0` diff) | `git diff cf8083d -- crates/storage/migrations/` returned empty |
| `chrono-tz` only in `crates/ui/Cargo.toml` | PASS | `git diff cf8083d -- '**/Cargo.toml'` shows only `+chrono-tz = { workspace = true }` in `crates/ui/Cargo.toml` |
| `crates/ui/src/primitives.rs` untouched | PASS (`0` diff) | `git diff cf8083d -- crates/ui/src/primitives.rs` returned empty (`TextBuffer`/`UiTextInput` in `text_edit.rs`/`text_input.rs`) |
| `UiBridge` keeps its 5 fields | PASS | `crates/ui/src/bridge.rs:361-372` (`cmd_tx`, `event_rx`, `progress_rx`, `heartbeat_rx`, `typography`) |
| Preserved APIs intact | PASS | `ChatWorkspaceView::new`, `ProgressWindowView::new`, `parse_markdown_blocks`, `render_markdown`, `FontManager::from_config`, `AppRuntime::start`, `ChatRepository::rename_conversation`, `CalendarService`, `PersonaManager` APIs preserved |
| All files `<= 500` lines | PASS | Max `.rs` file in `crates/` is `496` lines (`crates/agents/src/tools/beacons.rs`); Wave 4 files max `487` (`acceptance_wave4_ui.rs`), `483` (`commands.rs`), `479` (`calendar/views.rs`), `477` (`layout/inspector.rs`), `470` (`chat/view.rs`), `462` (`chat/state.rs`), `460` (`persona_panel.rs`) |
| Module split notes vs. §16 | PASS (justified) | `crates/ui/src/markdown.rs` was split into `crates/ui/src/markdown/{mod,render}.rs` (`374` + `276` = `650` lines) to satisfy the mandatory `<= 500`-line gate while keeping `crate::markdown` API identical. Authorized splits `beacons/cards.rs` (`220L`), `layout/threads_pane.rs` (`225L`), and `persona/src/manager_conv.rs` (`84L`) were used; `calendar/agenda.rs` was not needed (`calendar/views.rs` is `479L`). |
| Zero sync disk I/O on GPUI reload | PASS | `ProgressWindowView::new` uses `fonts.refresh_resolved_from_system(cx)`; `UiCommand::ReloadTypography` runs `reload_typography_and_fonts` off-thread via `tokio::task::spawn_blocking` (`AppConfig::load_or_default` + `scan_and_validate_fonts`) and applies via `UiEvent::TypographyUpdated` -> `FontManager::apply_preloaded` |

## 3. Differential Behavior Verification (`cf8083d` -> Working Tree)

| Delta | Area / Files | Classification | Rationale |
|---|---|---|---|
| Launch `window.focus(&fh)` | `crates/app/src/gui.rs` | `INTENDED` | Fixes unfocused composer at startup (`ISS-026`) |
| Shared `TextBuffer` (`cursor_chars`, `selected_all`, word delete, Shift fallback, `has_mod` guard, empty-clip safety) | `crates/ui/src/text_edit.rs`, `chat/composer.rs`, `chat/stage.rs`, `chat/view.rs` | `INTENDED` | Enables full cursor editing, `Ctrl+Shift+B` non-insertion, `Ctrl/Alt+Enter` ignore, `max_h(160)+overflow_y_scroll`, and pre-hydration draft preservation (`ISS-026`) |
| Split `engine_banner_error` / `action_banner_error` + `ConversationsUpdated` + `Hydrated(same_conv)` streaming preservation + `persona_id` emotion guard + `toast_beacon` clear + `cx.notify()` | `crates/ui/src/chat/{state,view,stage}.rs`, `bridge.rs`, `calendar/{mod,editors}.rs`, `ui_tests.rs` | `INTENDED` | Isolates per-thread/per-persona/per-subsystem state and aligns `ui_tests.rs` assertions per §16 (`ISS-029`) |
| Structured `MarkdownBlock::Table` & `OrderedListItem`, `Vec<ActiveItem>`/`Vec<ActiveList>` stack, link URL display, quote/item `\n\n` breaks, `overflow_x_scroll` + `"Copied"` state | `crates/ui/src/markdown/{mod,render}.rs`, `chat/message_view.rs` | `INTENDED` | Fixes GFM table mashing, nested lists, multi-para quotes, links, numbering, and code block UX (`ISS-030`) |
| `on_window_closed` cleanup, `"Cancelling..."` state, `text_on_accent` on Decline, `"+N more"`, `.ttc` all-face validation, `(u64, usize)` `RegisteredUserFonts` dedup, CI family match, `ReloadTypography` off-thread reload, `try_send` warn | `crates/app/src/{gui,main,runtime,commands,settings_store}.rs`, `crates/ui/src/{progress_window,library_panel,diagnostics}.rs`, `typography/{mod,loader}.rs` | `INTENDED` | Eliminates stale handles, sync GPUI font reloads, dark-on-danger contrast, and silent drops (`ISS-031`) |
| `flex_wrap`, `min_w_0`, stacked headers, removed `max_h_48` nested scroll traps, `.min_h_0()` on `progress-ops-scroll` | `beacons/{drawer,settings,cards}.rs`, `calendar/{mod,views}.rs`, `persona_panel.rs`, `diagnostics.rs`, `library_panel.rs`, `progress_window.rs`, `layout/threads_pane.rs` | `INTENDED` | Resolves `390px` inspector clipping and scroll traps (`ISS-027`) |
| `UiTextInput`, interactive Persona/Calendar/Thread CRUD, `parse_schedule_when` bounds, local-TZ DST-safe `Day` + task-inclusive `Agenda`, `RefreshBeacons`, `SourceRef::None` guard, streaming `Ask Persona` guard, ownership-enforced `repo_chat`/`manager_conv` + TX `delete_routine` / `set_routine_active` | `text_input.rs`, `layout/{inspector,threads_pane}.rs`, `calendar/{editors,views}.rs`, `beacons/{cards,drawer,settings}.rs`, `persona_panel.rs`, `repo_chat.rs`, `repo_calendar{,_codec}.rs`, `calendar/service.rs`, `persona/manager{,_conv}.rs`, `app/commands{,_calendar}.rs` | `INTENDED` | Replaces stubbed CRUD buttons with full interactive editors and ownership/FK-safe backend operations (`ISS-028`) |
| `settings_store.rs` uses `spawn_blocking(AppConfig::load_or_default)` instead of `tokio::fs::read_to_string` | `crates/app/src/settings_store.rs:141` | `INTENDED` (minor divergence) | Proposal §6.4 mentioned `tokio::fs::read_to_string`; `spawn_blocking(AppConfig::load_or_default)` remains off GPUI and Tokio reactor threads while reusing existing config parsing/env-override logic |
| Post-amendment UTF-8 char-boundary safety in `parse_schedule_when` | `crates/ui/src/calendar/editors.rs:103-130`, `crates/ui/tests/acceptance_wave4_ui.rs:194-196` | `INTENDED` | Replaced byte-indexed `rest.split_at(rest.len() - 1)` with `rest.char_indices().next_back()` + `num_str.is_empty()` guard so multi-byte inputs (`"+é"`, `"+1é"`, `"+1⏰"`) return `Err(...)` instead of panicking |

Zero `UNINTENDED` or `UNKNOWN` behavioral regressions were observed.

## 4. Full `./scripts/verify.sh` Verification (Post-Revert & Post-Amendment)

Executed `./scripts/verify.sh` after all fixes, after reverting all manual mutation spot-checks, and after the `parse_schedule_when` UTF-8 amendment:
- `[1/8] cargo fmt --all -- --check`: PASS
- `[2/8] cargo clippy --workspace --all-targets --all-features -- -D warnings`: PASS
- `[3/8] cargo test --workspace --lib`: PASS (`18 passed; 0 failed`)
- `[4/8] cargo test --workspace --tests`: PASS (`173 passed; 0 failed` across 16 workspace crates / 33 test targets)
- `[5/8] RUSTDOCFLAGS='-D warnings' cargo doc --workspace --no-deps`: PASS
- `[6/8] File-size gate (<= 500 lines for .rs, .md, .toml, .sh)`: PASS
- `[7/8] Placeholder gate (zero stubs/TODO/FIXME in production code)`: PASS
- `[8/8] cargo build --workspace --all-targets`: PASS
