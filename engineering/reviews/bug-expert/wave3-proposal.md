# Programming Bug Expert Proposal Review — Wave 3 (`ISS-020`..`ISS-025`)

- **Reviewer:** `programming-bug-expert` (`25f8feca-64f8-4c88-9ccf-527dc855c7bd`)
- **Timestamp:** 2026-12-15T03:36:11Z
- **Proposal Reviewed:** `engineering/proposals/wave3-calendar-beacons-app.md`
- **Verdict:** `VOTE: APPROVE`

## Key Guardrails Passed to Implementation
1. In `lifecycle.rs`, `TransitionAction::Escalate` on `Snoozed` wakes to `Active` ONLY when `new_severity == Critical`; sub-critical escalations preserve `Snoozed` while updating severity/escalation_count/audit log.
2. In `evaluator.rs`, skip any recurring occurrence with `occ_end <= now` so <5m events never emit already-expired `Urgent` toasts; log+`continue` on bad `ev.rrule`; check expiry (including `Snoozed`) before `WakeFromSnooze` in both `reconcile_startup` and `evaluate_tick`.
3. In `turn_runner.rs` auto-rename: also check `emit_conversation_reports`/`emit_conversation_tools` or ensure `Hydrated` only fires safely around first-turn rename so persisted tool cards aren't lost.
