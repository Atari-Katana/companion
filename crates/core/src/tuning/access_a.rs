//! Field getters, setters, and range clamping for `catalog_a` domains (`Engine`, `Context`, `Memory`, `Emotion`).

use super::{TunableValue, TuningConfig};

pub(super) fn clamp_u(val: &mut u64, min: u64, max: u64) {
    *val = (*val).clamp(min, max);
}

pub(super) fn clamp_f(val: &mut f64, min: f64, max: f64, fallback: f64) {
    if !val.is_finite() {
        *val = fallback;
    } else {
        *val = val.clamp(min, max);
    }
}

pub(super) fn set_u(
    dst: &mut u64,
    val: TunableValue,
    key: &str,
    min: u64,
    max: u64,
) -> Result<(), String> {
    let TunableValue::Uint(v) = val else {
        return Err(format!("expected Uint for `{key}`"));
    };
    if !(min..=max).contains(&v) {
        return Err(format!("value {v} out of range {min}..={max} for `{key}`"));
    }
    *dst = v;
    Ok(())
}

pub(super) fn set_f(
    dst: &mut f64,
    val: TunableValue,
    key: &str,
    min: f64,
    max: f64,
) -> Result<(), String> {
    let TunableValue::Float(v) = val else {
        return Err(format!("expected Float for `{key}`"));
    };
    if !v.is_finite() || !(min..=max).contains(&v) {
        return Err(format!("value {v} out of range {min}..={max} for `{key}`"));
    }
    *dst = v;
    Ok(())
}

pub(super) fn set_b(dst: &mut bool, val: TunableValue, key: &str) -> Result<(), String> {
    let TunableValue::Bool(v) = val else {
        return Err(format!("expected Bool for `{key}`"));
    };
    *dst = v;
    Ok(())
}

pub(super) fn clamp_a(c: &mut TuningConfig) {
    clamp_f(&mut c.engine.chat_temperature, 0.1, 0.95, 0.7);
    clamp_f(&mut c.engine.chat_top_p, 0.5, 1.0, 0.9);
    clamp_f(&mut c.engine.chat_presence_penalty, 0.0, 0.5, 0.15);
    clamp_f(&mut c.engine.chat_frequency_penalty, 0.0, 0.2, 0.0);
    clamp_u(&mut c.engine.chat_max_completion_tokens, 64, 8192);
    clamp_u(&mut c.engine.connect_timeout_secs, 1, 30);
    clamp_u(&mut c.engine.request_timeout_secs, 15, 600);
    clamp_u(&mut c.engine.stream_idle_timeout_secs, 10, 300);
    clamp_u(&mut c.engine.health_probe_timeout_secs, 1, 30);
    clamp_u(&mut c.engine.token_count_timeout_secs, 1, 30);
    clamp_u(&mut c.engine.sse_channel_capacity, 16, 1024);
    clamp_u(&mut c.engine.http_pool_max_idle_per_host, 1, 64);
    clamp_u(&mut c.engine.http_pool_idle_timeout_secs, 10, 600);
    clamp_u(&mut c.engine.health_probe_cadence_secs, 5, 120);

    clamp_u(&mut c.context.default_max_tokens, 512, 131_072);
    clamp_u(&mut c.context.completion_reserve_tokens, 128, 8192);
    clamp_u(&mut c.context.operational_pct, 2, 40);
    clamp_u(&mut c.context.memory_pct, 5, 50);
    clamp_u(&mut c.context.small_window_reserve_divisor, 2, 8);
    clamp_u(&mut c.context.cpt_default_milli, 1500, 8000);
    clamp_f(&mut c.context.cpt_ema_alpha, 0.05, 0.8, 0.25);
    clamp_u(&mut c.context.token_cache_capacity, 32, 2048);
    clamp_u(&mut c.context.token_cache_max_bytes, 512, 65_536);
    clamp_f(
        &mut c.context.classifier_uncertainty_threshold,
        0.3,
        0.95,
        0.65,
    );
    clamp_u(&mut c.context.classifier_llm_min_words, 1, 32);
    clamp_u(&mut c.context.classifier_llm_max_tokens, 16, 256);
    clamp_u(&mut c.context.history_min_tokens, 16, 1024);

    clamp_u(&mut c.memory.recall_max_results, 1, 32);
    clamp_f(&mut c.memory.recall_min_score, 0.0, 0.9, 0.05);
    clamp_f(&mut c.memory.library_recall_min_score, 0.0, 0.9, 0.05);
    clamp_u(&mut c.memory.embedding_cache_capacity, 16, 1024);
    clamp_u(&mut c.memory.bge_max_threads, 1, 16);
    clamp_u(&mut c.memory.bge_parallel_min_out_dim, 32, 1024);
    clamp_u(&mut c.memory.bge_parallel_min_seq_len, 1, 32);
    clamp_u(&mut c.memory.bge_max_seq_len, 32, 512);
    clamp_u(&mut c.memory.http_embed_timeout_secs, 2, 120);
    clamp_u(&mut c.memory.fact_page_limit, 20, 1000);
    clamp_u(&mut c.memory.consolidation_summarize_threshold, 5, 200);
    clamp_u(&mut c.memory.consolidation_reflect_min_facts, 1, 100);
    clamp_u(&mut c.memory.consolidation_cadence_secs, 30, 3600);
    clamp_u(&mut c.memory.lexical_dims, 32, 1024);

    clamp_f(&mut c.emotion.max_appraisal_delta, 0.05, 0.75, 0.35);
    clamp_u(&mut c.emotion.appraisal_max_tokens, 24, 256);
    clamp_f(&mut c.emotion.appraisal_temperature, 0.0, 1.0, 0.0);
    clamp_u(&mut c.emotion.appraisal_min_chars, 0, 128);
    clamp_u(&mut c.emotion.tick_cadence_secs, 1, 30);
    clamp_f(&mut c.emotion.user_affect_scale, 0.1, 2.0, 1.0);
    clamp_f(&mut c.emotion.memory_cue_boost, 0.0, 0.5, 0.12);
    clamp_u(&mut c.emotion.decay_half_life_secs, 10, 3600);
    clamp_u(&mut c.emotion.flush_dirty_cadence_secs, 1, 60);
}

pub(super) fn get_a(c: &TuningConfig, key: &str) -> Option<TunableValue> {
    use TunableValue::{Bool as VBool, Float as VFloat, Uint as VUint};
    Some(match key {
        "engine.chat_temperature" => VFloat(c.engine.chat_temperature),
        "engine.chat_top_p" => VFloat(c.engine.chat_top_p),
        "engine.chat_presence_penalty" => VFloat(c.engine.chat_presence_penalty),
        "engine.chat_frequency_penalty" => VFloat(c.engine.chat_frequency_penalty),
        "engine.chat_max_completion_tokens" => VUint(c.engine.chat_max_completion_tokens),
        "engine.connect_timeout_secs" => VUint(c.engine.connect_timeout_secs),
        "engine.request_timeout_secs" => VUint(c.engine.request_timeout_secs),
        "engine.stream_idle_timeout_secs" => VUint(c.engine.stream_idle_timeout_secs),
        "engine.health_probe_timeout_secs" => VUint(c.engine.health_probe_timeout_secs),
        "engine.token_count_timeout_secs" => VUint(c.engine.token_count_timeout_secs),
        "engine.sse_channel_capacity" => VUint(c.engine.sse_channel_capacity),
        "engine.http_pool_max_idle_per_host" => VUint(c.engine.http_pool_max_idle_per_host),
        "engine.http_pool_idle_timeout_secs" => VUint(c.engine.http_pool_idle_timeout_secs),
        "engine.health_probe_cadence_secs" => VUint(c.engine.health_probe_cadence_secs),
        "context.default_max_tokens" => VUint(c.context.default_max_tokens),
        "context.completion_reserve_tokens" => VUint(c.context.completion_reserve_tokens),
        "context.operational_pct" => VUint(c.context.operational_pct),
        "context.memory_pct" => VUint(c.context.memory_pct),
        "context.small_window_reserve_divisor" => VUint(c.context.small_window_reserve_divisor),
        "context.cpt_default_milli" => VUint(c.context.cpt_default_milli),
        "context.cpt_ema_alpha" => VFloat(c.context.cpt_ema_alpha),
        "context.token_cache_capacity" => VUint(c.context.token_cache_capacity),
        "context.token_cache_max_bytes" => VUint(c.context.token_cache_max_bytes),
        "context.classifier_uncertainty_threshold" => {
            VFloat(c.context.classifier_uncertainty_threshold)
        }
        "context.classifier_llm_min_words" => VUint(c.context.classifier_llm_min_words),
        "context.classifier_llm_max_tokens" => VUint(c.context.classifier_llm_max_tokens),
        "context.history_min_tokens" => VUint(c.context.history_min_tokens),
        "memory.recall_max_results" => VUint(c.memory.recall_max_results),
        "memory.recall_min_score" => VFloat(c.memory.recall_min_score),
        "memory.library_recall_min_score" => VFloat(c.memory.library_recall_min_score),
        "memory.embedding_cache_capacity" => VUint(c.memory.embedding_cache_capacity),
        "memory.bge_max_threads" => VUint(c.memory.bge_max_threads),
        "memory.bge_parallel_min_out_dim" => VUint(c.memory.bge_parallel_min_out_dim),
        "memory.bge_parallel_min_seq_len" => VUint(c.memory.bge_parallel_min_seq_len),
        "memory.bge_max_seq_len" => VUint(c.memory.bge_max_seq_len),
        "memory.http_embed_timeout_secs" => VUint(c.memory.http_embed_timeout_secs),
        "memory.fact_page_limit" => VUint(c.memory.fact_page_limit),
        "memory.consolidation_summarize_threshold" => {
            VUint(c.memory.consolidation_summarize_threshold)
        }
        "memory.consolidation_reflect_min_facts" => VUint(c.memory.consolidation_reflect_min_facts),
        "memory.consolidation_cadence_secs" => VUint(c.memory.consolidation_cadence_secs),
        "memory.lexical_dims" => VUint(c.memory.lexical_dims),
        "emotion.max_appraisal_delta" => VFloat(c.emotion.max_appraisal_delta),
        "emotion.appraisal_max_tokens" => VUint(c.emotion.appraisal_max_tokens),
        "emotion.appraisal_temperature" => VFloat(c.emotion.appraisal_temperature),
        "emotion.appraisal_min_chars" => VUint(c.emotion.appraisal_min_chars),
        "emotion.tick_cadence_secs" => VUint(c.emotion.tick_cadence_secs),
        "emotion.user_affect_scale" => VFloat(c.emotion.user_affect_scale),
        "emotion.memory_cue_boost" => VFloat(c.emotion.memory_cue_boost),
        "emotion.decay_half_life_secs" => VUint(c.emotion.decay_half_life_secs),
        "emotion.flush_dirty_cadence_secs" => VUint(c.emotion.flush_dirty_cadence_secs),
        "emotion.appraisal_enabled" => VBool(c.emotion.appraisal_enabled),
        _ => return None,
    })
}

pub(super) fn set_a(
    c: &mut TuningConfig,
    key: &str,
    v: TunableValue,
) -> Option<Result<(), String>> {
    Some(match key {
        "engine.chat_temperature" => set_f(&mut c.engine.chat_temperature, v, key, 0.1, 0.95),
        "engine.chat_top_p" => set_f(&mut c.engine.chat_top_p, v, key, 0.5, 1.0),
        "engine.chat_presence_penalty" => {
            set_f(&mut c.engine.chat_presence_penalty, v, key, 0.0, 0.5)
        }
        "engine.chat_frequency_penalty" => {
            set_f(&mut c.engine.chat_frequency_penalty, v, key, 0.0, 0.2)
        }
        "engine.chat_max_completion_tokens" => {
            set_u(&mut c.engine.chat_max_completion_tokens, v, key, 64, 8192)
        }
        "engine.connect_timeout_secs" => set_u(&mut c.engine.connect_timeout_secs, v, key, 1, 30),
        "engine.request_timeout_secs" => set_u(&mut c.engine.request_timeout_secs, v, key, 15, 600),
        "engine.stream_idle_timeout_secs" => {
            set_u(&mut c.engine.stream_idle_timeout_secs, v, key, 10, 300)
        }
        "engine.health_probe_timeout_secs" => {
            set_u(&mut c.engine.health_probe_timeout_secs, v, key, 1, 30)
        }
        "engine.token_count_timeout_secs" => {
            set_u(&mut c.engine.token_count_timeout_secs, v, key, 1, 30)
        }
        "engine.sse_channel_capacity" => {
            set_u(&mut c.engine.sse_channel_capacity, v, key, 16, 1024)
        }
        "engine.http_pool_max_idle_per_host" => {
            set_u(&mut c.engine.http_pool_max_idle_per_host, v, key, 1, 64)
        }
        "engine.http_pool_idle_timeout_secs" => {
            set_u(&mut c.engine.http_pool_idle_timeout_secs, v, key, 10, 600)
        }
        "engine.health_probe_cadence_secs" => {
            set_u(&mut c.engine.health_probe_cadence_secs, v, key, 5, 120)
        }
        "context.default_max_tokens" => {
            set_u(&mut c.context.default_max_tokens, v, key, 512, 131_072)
        }
        "context.completion_reserve_tokens" => {
            set_u(&mut c.context.completion_reserve_tokens, v, key, 128, 8192)
        }
        "context.operational_pct" => set_u(&mut c.context.operational_pct, v, key, 2, 40),
        "context.memory_pct" => set_u(&mut c.context.memory_pct, v, key, 5, 50),
        "context.small_window_reserve_divisor" => {
            set_u(&mut c.context.small_window_reserve_divisor, v, key, 2, 8)
        }
        "context.cpt_default_milli" => set_u(&mut c.context.cpt_default_milli, v, key, 1500, 8000),
        "context.cpt_ema_alpha" => set_f(&mut c.context.cpt_ema_alpha, v, key, 0.05, 0.8),
        "context.token_cache_capacity" => {
            set_u(&mut c.context.token_cache_capacity, v, key, 32, 2048)
        }
        "context.token_cache_max_bytes" => {
            set_u(&mut c.context.token_cache_max_bytes, v, key, 512, 65_536)
        }
        "context.classifier_uncertainty_threshold" => set_f(
            &mut c.context.classifier_uncertainty_threshold,
            v,
            key,
            0.3,
            0.95,
        ),
        "context.classifier_llm_min_words" => {
            set_u(&mut c.context.classifier_llm_min_words, v, key, 1, 32)
        }
        "context.classifier_llm_max_tokens" => {
            set_u(&mut c.context.classifier_llm_max_tokens, v, key, 16, 256)
        }
        "context.history_min_tokens" => set_u(&mut c.context.history_min_tokens, v, key, 16, 1024),
        "memory.recall_max_results" => set_u(&mut c.memory.recall_max_results, v, key, 1, 32),
        "memory.recall_min_score" => set_f(&mut c.memory.recall_min_score, v, key, 0.0, 0.9),
        "memory.library_recall_min_score" => {
            set_f(&mut c.memory.library_recall_min_score, v, key, 0.0, 0.9)
        }
        "memory.embedding_cache_capacity" => {
            set_u(&mut c.memory.embedding_cache_capacity, v, key, 16, 1024)
        }
        "memory.bge_max_threads" => set_u(&mut c.memory.bge_max_threads, v, key, 1, 16),
        "memory.bge_parallel_min_out_dim" => {
            set_u(&mut c.memory.bge_parallel_min_out_dim, v, key, 32, 1024)
        }
        "memory.bge_parallel_min_seq_len" => {
            set_u(&mut c.memory.bge_parallel_min_seq_len, v, key, 1, 32)
        }
        "memory.bge_max_seq_len" => set_u(&mut c.memory.bge_max_seq_len, v, key, 32, 512),
        "memory.http_embed_timeout_secs" => {
            set_u(&mut c.memory.http_embed_timeout_secs, v, key, 2, 120)
        }
        "memory.fact_page_limit" => set_u(&mut c.memory.fact_page_limit, v, key, 20, 1000),
        "memory.consolidation_summarize_threshold" => set_u(
            &mut c.memory.consolidation_summarize_threshold,
            v,
            key,
            5,
            200,
        ),
        "memory.consolidation_reflect_min_facts" => set_u(
            &mut c.memory.consolidation_reflect_min_facts,
            v,
            key,
            1,
            100,
        ),
        "memory.consolidation_cadence_secs" => {
            set_u(&mut c.memory.consolidation_cadence_secs, v, key, 30, 3600)
        }
        "memory.lexical_dims" => set_u(&mut c.memory.lexical_dims, v, key, 32, 1024),
        "emotion.max_appraisal_delta" => {
            set_f(&mut c.emotion.max_appraisal_delta, v, key, 0.05, 0.75)
        }
        "emotion.appraisal_max_tokens" => {
            set_u(&mut c.emotion.appraisal_max_tokens, v, key, 24, 256)
        }
        "emotion.appraisal_temperature" => {
            set_f(&mut c.emotion.appraisal_temperature, v, key, 0.0, 1.0)
        }
        "emotion.appraisal_min_chars" => set_u(&mut c.emotion.appraisal_min_chars, v, key, 0, 128),
        "emotion.tick_cadence_secs" => set_u(&mut c.emotion.tick_cadence_secs, v, key, 1, 30),
        "emotion.user_affect_scale" => set_f(&mut c.emotion.user_affect_scale, v, key, 0.1, 2.0),
        "emotion.memory_cue_boost" => set_f(&mut c.emotion.memory_cue_boost, v, key, 0.0, 0.5),
        "emotion.decay_half_life_secs" => {
            set_u(&mut c.emotion.decay_half_life_secs, v, key, 10, 3600)
        }
        "emotion.flush_dirty_cadence_secs" => {
            set_u(&mut c.emotion.flush_dirty_cadence_secs, v, key, 1, 60)
        }
        "emotion.appraisal_enabled" => set_b(&mut c.emotion.appraisal_enabled, v, key),
        _ => return None,
    })
}
