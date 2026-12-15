//! Field getters, setters, and range clamping for `catalog_b` domains (`Verify`, `Agents`, `Pipeline`, `Storage`, `Operations`, `Autotune`).

use super::access_a::{clamp_f, clamp_u, set_b as set_bool, set_f, set_u};
use super::{TunableValue, TuningConfig};

pub(super) fn clamp_b(c: &mut TuningConfig) {
    clamp_u(&mut c.verify.max_questions, 1, 10);
    clamp_u(&mut c.verify.max_evidence_per_question, 1, 12);
    clamp_u(&mut c.verify.max_tokens_per_step, 64, 2048);
    clamp_u(&mut c.verify.step1_draft_max_tokens, 128, 4096);
    clamp_u(&mut c.verify.step2_plan_max_tokens, 64, 1024);
    clamp_u(&mut c.verify.step3_qa_max_tokens, 64, 1024);
    clamp_u(&mut c.verify.step4_crosscheck_max_tokens, 64, 1024);
    clamp_u(&mut c.verify.step6_revise_max_tokens, 128, 4096);
    clamp_f(&mut c.verify.temperature, 0.0, 1.0, 0.1);
    clamp_u(&mut c.verify.app_evidence_reserved_slots, 1, 8);
    clamp_u(&mut c.verify.recent_history_evidence_turns, 1, 24);

    clamp_u(&mut c.agents.max_tool_depth, 1, 16);
    clamp_u(&mut c.agents.max_duration_secs, 5, 300);
    clamp_f(&mut c.agents.temperature, 0.0, 1.2, 0.2);
    clamp_u(&mut c.agents.tool_updates_channel_cap, 8, 512);
    clamp_u(&mut c.agents.history_window_turns, 1, 40);
    clamp_u(&mut c.agents.tool_retry_limit, 0, 5);
    clamp_u(&mut c.agents.tool_result_max_chars, 256, 16_384);
    clamp_u(&mut c.agents.preamble_max_tokens, 64, 2048);

    clamp_u(&mut c.pipeline.post_turn_settle_ms, 0, 2000);
    clamp_u(&mut c.pipeline.auto_rename_max_chars, 12, 120);
    clamp_u(&mut c.pipeline.cmd_channel_capacity, 16, 1024);
    clamp_u(&mut c.pipeline.event_channel_capacity, 64, 4096);
    clamp_u(&mut c.pipeline.event_bus_capacity, 32, 2048);
    clamp_u(&mut c.pipeline.tokio_worker_threads, 1, 16);

    clamp_u(&mut c.storage.busy_timeout_ms, 500, 30_000);
    clamp_u(&mut c.storage.max_connections, 1, 32);
    clamp_u(&mut c.storage.state_flush_cadence_secs, 1, 60);
    clamp_u(&mut c.storage.wal_autocheckpoint_pages, 100, 10_000);
    clamp_u(&mut c.storage.cache_size_kib, 512, 65_536);
    clamp_u(&mut c.storage.list_messages_limit, 10, 500);

    clamp_u(&mut c.operations.library_chunk_chars, 256, 4096);
    clamp_u(&mut c.operations.library_chunk_overlap_chars, 0, 512);
    clamp_u(&mut c.operations.library_scan_cadence_secs, 2, 120);
    clamp_u(&mut c.operations.library_max_file_mb, 1, 256);
    clamp_u(&mut c.operations.calendar_lookahead_hours, 1, 168);
    clamp_u(&mut c.operations.beacons_context_token_budget, 64, 2048);
    clamp_f(
        &mut c.operations.beacons_dismiss_penalty_weight,
        0.0,
        0.8,
        0.25,
    );
    clamp_f(
        &mut c.operations.beacons_mood_influence_scale,
        0.0,
        0.25,
        0.05,
    );
    clamp_f(&mut c.operations.tts_default_rate, 0.5, 2.0, 1.0);
    clamp_u(&mut c.operations.progress_visibility_threshold_ms, 50, 5000);

    clamp_u(&mut c.autotune.heartbeat_cadence, 1, 60);
    clamp_f(&mut c.autotune.throughput_weight, 0.05, 0.95, 0.5);
    clamp_f(&mut c.autotune.accuracy_weight, 0.05, 0.95, 0.5);
    clamp_f(&mut c.autotune.exploration_step_scale, 0.02, 0.5, 0.15);
    clamp_f(&mut c.autotune.min_improvement_pct, 0.0, 10.0, 0.25);
    clamp_f(&mut c.autotune.rollback_regression_pct, 0.1, 20.0, 2.0);
}

pub(super) fn get_b(c: &TuningConfig, key: &str) -> Option<TunableValue> {
    use TunableValue::{Bool as VBool, Float as VFloat, Uint as VUint};
    Some(match key {
        "verify.max_questions" => VUint(c.verify.max_questions),
        "verify.max_evidence_per_question" => VUint(c.verify.max_evidence_per_question),
        "verify.max_tokens_per_step" => VUint(c.verify.max_tokens_per_step),
        "verify.step1_draft_max_tokens" => VUint(c.verify.step1_draft_max_tokens),
        "verify.step2_plan_max_tokens" => VUint(c.verify.step2_plan_max_tokens),
        "verify.step3_qa_max_tokens" => VUint(c.verify.step3_qa_max_tokens),
        "verify.step4_crosscheck_max_tokens" => VUint(c.verify.step4_crosscheck_max_tokens),
        "verify.step6_revise_max_tokens" => VUint(c.verify.step6_revise_max_tokens),
        "verify.temperature" => VFloat(c.verify.temperature),
        "verify.app_evidence_reserved_slots" => VUint(c.verify.app_evidence_reserved_slots),
        "verify.recent_history_evidence_turns" => VUint(c.verify.recent_history_evidence_turns),
        "agents.max_tool_depth" => VUint(c.agents.max_tool_depth),
        "agents.max_duration_secs" => VUint(c.agents.max_duration_secs),
        "agents.temperature" => VFloat(c.agents.temperature),
        "agents.tool_updates_channel_cap" => VUint(c.agents.tool_updates_channel_cap),
        "agents.history_window_turns" => VUint(c.agents.history_window_turns),
        "agents.tool_retry_limit" => VUint(c.agents.tool_retry_limit),
        "agents.tool_result_max_chars" => VUint(c.agents.tool_result_max_chars),
        "agents.parallel_tool_dispatch" => VBool(c.agents.parallel_tool_dispatch),
        "agents.require_write_confirmation" => VBool(c.agents.require_write_confirmation),
        "agents.preamble_max_tokens" => VUint(c.agents.preamble_max_tokens),
        "pipeline.post_turn_settle_ms" => VUint(c.pipeline.post_turn_settle_ms),
        "pipeline.post_turn_classify_enabled" => VBool(c.pipeline.post_turn_classify_enabled),
        "pipeline.post_turn_extract_enabled" => VBool(c.pipeline.post_turn_extract_enabled),
        "pipeline.classify_only_when_uncertain" => VBool(c.pipeline.classify_only_when_uncertain),
        "pipeline.auto_rename_max_chars" => VUint(c.pipeline.auto_rename_max_chars),
        "pipeline.cmd_channel_capacity" => VUint(c.pipeline.cmd_channel_capacity),
        "pipeline.event_channel_capacity" => VUint(c.pipeline.event_channel_capacity),
        "pipeline.event_bus_capacity" => VUint(c.pipeline.event_bus_capacity),
        "pipeline.tokio_worker_threads" => VUint(c.pipeline.tokio_worker_threads),
        "pipeline.preempt_background_on_send" => VBool(c.pipeline.preempt_background_on_send),
        "storage.busy_timeout_ms" => VUint(c.storage.busy_timeout_ms),
        "storage.max_connections" => VUint(c.storage.max_connections),
        "storage.state_flush_cadence_secs" => VUint(c.storage.state_flush_cadence_secs),
        "storage.wal_autocheckpoint_pages" => VUint(c.storage.wal_autocheckpoint_pages),
        "storage.cache_size_kib" => VUint(c.storage.cache_size_kib),
        "storage.list_messages_limit" => VUint(c.storage.list_messages_limit),
        "storage.integrity_check_on_open" => VBool(c.storage.integrity_check_on_open),
        "storage.persist_autotune_profile" => VBool(c.storage.persist_autotune_profile),
        "ops.library_chunk_chars" => VUint(c.operations.library_chunk_chars),
        "ops.library_chunk_overlap_chars" => VUint(c.operations.library_chunk_overlap_chars),
        "ops.library_scan_cadence_secs" => VUint(c.operations.library_scan_cadence_secs),
        "ops.library_max_file_mb" => VUint(c.operations.library_max_file_mb),
        "ops.calendar_lookahead_hours" => VUint(c.operations.calendar_lookahead_hours),
        "ops.beacons_context_token_budget" => VUint(c.operations.beacons_context_token_budget),
        "ops.beacons_dismiss_penalty_weight" => VFloat(c.operations.beacons_dismiss_penalty_weight),
        "ops.beacons_mood_influence_scale" => VFloat(c.operations.beacons_mood_influence_scale),
        "ops.tts_default_rate" => VFloat(c.operations.tts_default_rate),
        "ops.progress_visibility_threshold_ms" => {
            VUint(c.operations.progress_visibility_threshold_ms)
        }
        "autotune.enabled" => VBool(c.autotune.enabled),
        "autotune.heartbeat_cadence" => VUint(c.autotune.heartbeat_cadence),
        "autotune.throughput_weight" => VFloat(c.autotune.throughput_weight),
        "autotune.accuracy_weight" => VFloat(c.autotune.accuracy_weight),
        "autotune.exploration_step_scale" => VFloat(c.autotune.exploration_step_scale),
        "autotune.min_improvement_pct" => VFloat(c.autotune.min_improvement_pct),
        "autotune.rollback_regression_pct" => VFloat(c.autotune.rollback_regression_pct),
        "autotune.microbench_enabled" => VBool(c.autotune.microbench_enabled),
        _ => return None,
    })
}

pub(super) fn set_b(
    c: &mut TuningConfig,
    key: &str,
    v: TunableValue,
) -> Option<Result<(), String>> {
    Some(match key {
        "verify.max_questions" => set_u(&mut c.verify.max_questions, v, key, 1, 10),
        "verify.max_evidence_per_question" => {
            set_u(&mut c.verify.max_evidence_per_question, v, key, 1, 12)
        }
        "verify.max_tokens_per_step" => set_u(&mut c.verify.max_tokens_per_step, v, key, 64, 2048),
        "verify.step1_draft_max_tokens" => {
            set_u(&mut c.verify.step1_draft_max_tokens, v, key, 128, 4096)
        }
        "verify.step2_plan_max_tokens" => {
            set_u(&mut c.verify.step2_plan_max_tokens, v, key, 64, 1024)
        }
        "verify.step3_qa_max_tokens" => set_u(&mut c.verify.step3_qa_max_tokens, v, key, 64, 1024),
        "verify.step4_crosscheck_max_tokens" => {
            set_u(&mut c.verify.step4_crosscheck_max_tokens, v, key, 64, 1024)
        }
        "verify.step6_revise_max_tokens" => {
            set_u(&mut c.verify.step6_revise_max_tokens, v, key, 128, 4096)
        }
        "verify.temperature" => set_f(&mut c.verify.temperature, v, key, 0.0, 1.0),
        "verify.app_evidence_reserved_slots" => {
            set_u(&mut c.verify.app_evidence_reserved_slots, v, key, 1, 8)
        }
        "verify.recent_history_evidence_turns" => {
            set_u(&mut c.verify.recent_history_evidence_turns, v, key, 1, 24)
        }
        "agents.max_tool_depth" => set_u(&mut c.agents.max_tool_depth, v, key, 1, 16),
        "agents.max_duration_secs" => set_u(&mut c.agents.max_duration_secs, v, key, 5, 300),
        "agents.temperature" => set_f(&mut c.agents.temperature, v, key, 0.0, 1.2),
        "agents.tool_updates_channel_cap" => {
            set_u(&mut c.agents.tool_updates_channel_cap, v, key, 8, 512)
        }
        "agents.history_window_turns" => set_u(&mut c.agents.history_window_turns, v, key, 1, 40),
        "agents.tool_retry_limit" => set_u(&mut c.agents.tool_retry_limit, v, key, 0, 5),
        "agents.tool_result_max_chars" => {
            set_u(&mut c.agents.tool_result_max_chars, v, key, 256, 16_384)
        }
        "agents.parallel_tool_dispatch" => set_bool(&mut c.agents.parallel_tool_dispatch, v, key),
        "agents.require_write_confirmation" => {
            set_bool(&mut c.agents.require_write_confirmation, v, key)
        }
        "agents.preamble_max_tokens" => set_u(&mut c.agents.preamble_max_tokens, v, key, 64, 2048),
        "pipeline.post_turn_settle_ms" => {
            set_u(&mut c.pipeline.post_turn_settle_ms, v, key, 0, 2000)
        }
        "pipeline.post_turn_classify_enabled" => {
            set_bool(&mut c.pipeline.post_turn_classify_enabled, v, key)
        }
        "pipeline.post_turn_extract_enabled" => {
            set_bool(&mut c.pipeline.post_turn_extract_enabled, v, key)
        }
        "pipeline.classify_only_when_uncertain" => {
            set_bool(&mut c.pipeline.classify_only_when_uncertain, v, key)
        }
        "pipeline.auto_rename_max_chars" => {
            set_u(&mut c.pipeline.auto_rename_max_chars, v, key, 12, 120)
        }
        "pipeline.cmd_channel_capacity" => {
            set_u(&mut c.pipeline.cmd_channel_capacity, v, key, 16, 1024)
        }
        "pipeline.event_channel_capacity" => {
            set_u(&mut c.pipeline.event_channel_capacity, v, key, 64, 4096)
        }
        "pipeline.event_bus_capacity" => {
            set_u(&mut c.pipeline.event_bus_capacity, v, key, 32, 2048)
        }
        "pipeline.tokio_worker_threads" => {
            set_u(&mut c.pipeline.tokio_worker_threads, v, key, 1, 16)
        }
        "pipeline.preempt_background_on_send" => {
            set_bool(&mut c.pipeline.preempt_background_on_send, v, key)
        }
        "storage.busy_timeout_ms" => set_u(&mut c.storage.busy_timeout_ms, v, key, 500, 30_000),
        "storage.max_connections" => set_u(&mut c.storage.max_connections, v, key, 1, 32),
        "storage.state_flush_cadence_secs" => {
            set_u(&mut c.storage.state_flush_cadence_secs, v, key, 1, 60)
        }
        "storage.wal_autocheckpoint_pages" => {
            set_u(&mut c.storage.wal_autocheckpoint_pages, v, key, 100, 10_000)
        }
        "storage.cache_size_kib" => set_u(&mut c.storage.cache_size_kib, v, key, 512, 65_536),
        "storage.list_messages_limit" => set_u(&mut c.storage.list_messages_limit, v, key, 10, 500),
        "storage.integrity_check_on_open" => {
            set_bool(&mut c.storage.integrity_check_on_open, v, key)
        }
        "storage.persist_autotune_profile" => {
            set_bool(&mut c.storage.persist_autotune_profile, v, key)
        }
        "ops.library_chunk_chars" => {
            set_u(&mut c.operations.library_chunk_chars, v, key, 256, 4096)
        }
        "ops.library_chunk_overlap_chars" => set_u(
            &mut c.operations.library_chunk_overlap_chars,
            v,
            key,
            0,
            512,
        ),
        "ops.library_scan_cadence_secs" => {
            set_u(&mut c.operations.library_scan_cadence_secs, v, key, 2, 120)
        }
        "ops.library_max_file_mb" => set_u(&mut c.operations.library_max_file_mb, v, key, 1, 256),
        "ops.calendar_lookahead_hours" => {
            set_u(&mut c.operations.calendar_lookahead_hours, v, key, 1, 168)
        }
        "ops.beacons_context_token_budget" => set_u(
            &mut c.operations.beacons_context_token_budget,
            v,
            key,
            64,
            2048,
        ),
        "ops.beacons_dismiss_penalty_weight" => set_f(
            &mut c.operations.beacons_dismiss_penalty_weight,
            v,
            key,
            0.0,
            0.8,
        ),
        "ops.beacons_mood_influence_scale" => set_f(
            &mut c.operations.beacons_mood_influence_scale,
            v,
            key,
            0.0,
            0.25,
        ),
        "ops.tts_default_rate" => set_f(&mut c.operations.tts_default_rate, v, key, 0.5, 2.0),
        "ops.progress_visibility_threshold_ms" => set_u(
            &mut c.operations.progress_visibility_threshold_ms,
            v,
            key,
            50,
            5000,
        ),
        "autotune.enabled" => set_bool(&mut c.autotune.enabled, v, key),
        "autotune.heartbeat_cadence" => set_u(&mut c.autotune.heartbeat_cadence, v, key, 1, 60),
        "autotune.throughput_weight" => {
            set_f(&mut c.autotune.throughput_weight, v, key, 0.05, 0.95)
        }
        "autotune.accuracy_weight" => set_f(&mut c.autotune.accuracy_weight, v, key, 0.05, 0.95),
        "autotune.exploration_step_scale" => {
            set_f(&mut c.autotune.exploration_step_scale, v, key, 0.02, 0.5)
        }
        "autotune.min_improvement_pct" => {
            set_f(&mut c.autotune.min_improvement_pct, v, key, 0.0, 10.0)
        }
        "autotune.rollback_regression_pct" => {
            set_f(&mut c.autotune.rollback_regression_pct, v, key, 0.1, 20.0)
        }
        "autotune.microbench_enabled" => set_bool(&mut c.autotune.microbench_enabled, v, key),
        _ => return None,
    })
}
