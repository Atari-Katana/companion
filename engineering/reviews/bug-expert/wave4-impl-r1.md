# Programming Bug Expert Post-Implementation Review — Wave 4 (Round 1)

- **Reviewer:** `programming-bug-expert` (`25f8feca-64f8-4c88-9ccf-527dc855c7bd`)
- **Timestamp:** 2026-12-15T05:19:51Z
- **Verdict:** `VOTE: REJECT`

## Blocking Defect
- **Multi-byte UTF-8 panic in `parse_schedule_when` (`crates/ui/src/calendar/editors.rs:103-110`, `ISS-028`):** `rest.split_at(rest.len() - 1)` indexes bytes rather than Unicode scalar boundaries, panicking on inputs like `"+é"`, `"+1é"`, or `"+1⏰"`. Must split via `rest.char_indices().next_back()` and add regression assertions in `crates/ui/tests/acceptance_wave4_ui.rs`.
