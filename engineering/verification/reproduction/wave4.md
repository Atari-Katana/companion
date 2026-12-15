# Wave 4 Pre-Fix Reproduction Log (`ISS-026`..`ISS-031`)

- **Baseline Commit:** `cf8083d` (`main`, unmodified `crates/*/src/**` and `migrations/**`)
- **Toolchain:** `rustc 1.99.1 (58cf8f9c3 2026-10-13)`, `cargo 1.99.1 (5f94df478 2026-08-27)`
- **Date (UTC):** `2026-12-15`

## Summary Matrix

| Issue | Test Binary | Pre-Fix Result |
|---|---|---|
| `ISS-026` | `companion-ui --test repro_wave4_ui` (2 tests) | 0 passed; 2 failed (cursor Left/Delete/Ctrl+A ignored; submit with `active_conversation == None` wipes draft) |
| `ISS-029` | `companion-ui --test repro_wave4_ui` (4 tests) | 0 passed; 4 failed (`EngineStatus::Healthy` wipes action `banner_error`; unguarded `EmotionStateUpdated`; `Hydrated` leaks verify/reasoning state; opening `Beacons` keeps `toast_beacon`) |
| `ISS-030` | `companion-ui --test repro_wave4_ui` (3 tests) | 0 passed; 3 failed (tables mashed into `Paragraph("NameValueFoo42")`; multi-para blockquote concatenated `"para 1para 2"`; links drop URLs & ordered lists drop numbering) |
| `ISS-031` | `companion-ui --test repro_wave4_ui` (1 test) | 0 passed; 1 failed (case-sensitive font family match `"inter"` vs `"Inter"`) |

Note: `ISS-027` (`390px` inspector clipping / nested `max_h_48` scroll traps / `progress-ops-scroll` `min_h_0`) and `ISS-028` (stubbed CRUD editors, unwired `RefreshBeacons`, UTC Day/Agenda) are structural layout/UI-wiring defects confirmed directly by source inspection in [wave4-ui-editors-layout.md](file:///home/davidjackson/companion/engineering/proposals/wave4-ui-editors-layout.md) and will also receive automated GPUI layout/interaction tests in Stage B.

## Observed Command Run & Exact Failing Outputs

### `cargo test -p companion-ui --test repro_wave4_ui -- --nocapture` (`EXIT:101`)
`test result: FAILED. 0 passed; 10 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.03s`

- `repro_iss026_composer_supports_cursor_left_delete_and_ctrl_a` — **FAILED**:
  `panicked at crates/ui/tests/repro_wave4_ui.rs:135:5: assertion 'left == right' failed: ISS-026: Left + 'l' must insert at cursor before 'o'` (`left: "helol"`, `right: "hello"`)
- `repro_iss026_submit_before_hydration_preserves_composer_draft` — **FAILED**:
  `panicked at crates/ui/tests/repro_wave4_ui.rs:176:5: assertion 'left == right' failed: ISS-026: submitting while active_conversation == None must NOT wipe composer draft` (`left: ""`, `right: "Important unsent prompt"`)
- `repro_iss029_engine_healthy_does_not_wipe_unrelated_banner_error` — **FAILED** (precheck passed, confirming `"dismiss-banner-err"` hitbox before `EngineStatus::Healthy`):
  `panicked at crates/ui/tests/repro_wave4_ui.rs:230:5: ISS-029: EngineStatus::Healthy must NOT wipe unrelated action banner_error ('library ingest failed')`
- `repro_iss029_emotion_update_guarded_by_persona_id` — **FAILED**:
  `panicked at crates/ui/tests/repro_wave4_ui.rs:261:9: assertion 'left == right' failed: ISS-029: EmotionStateUpdated for Persona B must NOT overwrite active Persona A` (`left: Some(PersonaId(46a4bf5a-d3b9-47f4-978d-4edc782d42ec))`, `right: Some(PersonaId(91bbd6fd-e9fa-4199-8f11-0d54629c8cb7))`)
- `repro_iss029_hydrated_clears_per_thread_verify_and_reasoning` — **FAILED**:
  `panicked at crates/ui/tests/repro_wave4_ui.rs:342:9: ISS-029: Hydrated must clear stale verify_reports from prior thread`
- `repro_iss029_opening_beacons_clears_toast_beacon` — **FAILED**:
  `panicked at crates/ui/tests/repro_wave4_ui.rs:378:9: ISS-029: opening InspectorPane::Beacons must clear transient toast_beacon`
- `repro_iss030_markdown_tables_preserve_structure` — **FAILED**:
  `panicked at crates/ui/tests/repro_wave4_ui.rs:388:5: ISS-030: markdown table must not mash cells into 'NameValueFoo42': [Paragraph("NameValueFoo42")]`
- `repro_iss030_markdown_nested_list_and_blockquote_preserve_blocks` — **FAILED**:
  `panicked at crates/ui/tests/repro_wave4_ui.rs:397:5: ISS-030: multi-paragraph blockquote must preserve paragraph break, got: [BlockQuote("para 1para 2")]`
- `repro_iss030_markdown_links_and_ordered_lists_preserve_urls_and_numbers` — **FAILED**:
  `panicked at crates/ui/tests/repro_wave4_ui.rs:413:5: ISS-030: markdown link must expose URL rather than dropping it: [Paragraph("Click here")]`
- `repro_iss031_typography_family_matching_is_case_insensitive` — **FAILED**:
  `panicked at crates/ui/tests/repro_wave4_ui.rs:432:5: assertion 'left == right' failed: ISS-031: family matching must match 'inter' -> 'Inter' case-insensitively (warn=Some("Configured font 'inter' and fallbacks () were not found; using GPUI default."))` (`left: None`, `right: Some("Inter")`)
