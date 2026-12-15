//! Engine startup and manual-refresh probe helper.
//!
//! 1. Responsibility: Probes Dreadnought `/health` + `/v1/models`, updates effective context limits, and notifies UI.
//! 2. Why it exists: Keeps `turn_runner.rs` cleanly under the 500-line ceiling while sharing probe logic.
//! 3. Architectural boundaries: Async Tokio helper; never touches GPUI threads.
//! 4. Dependencies: `tokio::sync::mpsc`, `companion-{core,engine,progress,ui}`, `crate::subscribers`.
//! 5. Relationships: Called from `crates/app/src/{runtime,commands}.rs`.

use std::sync::atomic::AtomicUsize;

use companion_core::EngineHealthState;
use companion_engine::DreadnoughtClient;
use companion_progress::{OperationKind, ProgressService};
use companion_ui::UiEvent;
use tokio::sync::mpsc;

use crate::subscribers::update_max_context_from_models;

/// Probes Dreadnought `/health` + `/v1/models` under `ProgressService`, updates `effective_max_context`, and emits status.
pub(crate) async fn probe_and_emit(
    client: &DreadnoughtClient,
    event_tx: &mpsc::Sender<UiEvent>,
    progress: &ProgressService,
    model_pref: Option<&str>,
    pinned_max_context: Option<usize>,
    effective_max_context: &AtomicUsize,
) {
    let op = progress.start(
        "Connecting to Dreadnought",
        OperationKind::EngineConnection,
        true,
    );
    let health = client.health().await;
    let fallback_model = model_pref
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let model_id = if health.state == EngineHealthState::Healthy {
        match client.list_models().await {
            Ok(models) => {
                update_max_context_from_models(&models, pinned_max_context, effective_max_context);
                models
                    .into_iter()
                    .map(|m| m.id.trim().to_owned())
                    .find(|id| !id.is_empty())
                    .or(fallback_model)
            }
            Err(_) => fallback_model,
        }
    } else {
        fallback_model
    };
    op.complete();

    let _ = event_tx
        .send(UiEvent::EngineStatus {
            state: health.state,
            model_id,
            latency_ms: health.latency_ms,
            error_summary: health.error_summary,
        })
        .await;
}
