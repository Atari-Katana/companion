//! Background HeartbeatService subscribers owned by the application runtime.
//!
//! 1. Responsibility: Runs health probes, state/emotion flushing, emotion ticking, and memory consolidation.
//! 2. Why it exists: Keeps periodic background probe and persistence logic modular and <=500 lines.
//! 3. Architectural boundaries: Application service subscribers registered on `HeartbeatService`.
//! 4. Dependencies: `async-trait`, `tokio::sync`, `companion-{core,engine,heartbeat,memory,persona,storage,ui}`.
//! 5. Relationships: Registered in `crates/app/src/runtime.rs` during `AppRuntime::start`.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use chrono::Utc;
use companion_beacons::BeaconService;
use companion_calendar::CalendarService;
use companion_core::{ConversationId, DomainEvent, EngineHealthState, EventBus};
use companion_engine::{DreadnoughtClient, ModelInfo};
use companion_heartbeat::{HeartbeatContext, HeartbeatSubscriber, SubscriberError};
use companion_library::LibraryService;
use companion_memory::{DreadnoughtLlmAdapter, EngramMemoryService};
use companion_persona::PersonaManager;
use companion_storage::ChatRepository;
use companion_ui::UiEvent;
use engram::LlmClient;
use tokio::sync::mpsc;

/// Periodic Dreadnought `/health` and `/v1/models` probe subscriber.
pub(crate) struct EngineHealthProbeSubscriber {
    pub client: DreadnoughtClient,
    pub event_bus: EventBus,
    pub event_tx: mpsc::Sender<UiEvent>,
    pub preferred_model: Option<String>,
    pub pinned_max_context: Option<usize>,
    pub effective_max_context: Arc<AtomicUsize>,
    pub last_state: Mutex<EngineHealthState>,
}

/// Updates `target` from `pinned_max` if configured, otherwise the largest advertised `ModelInfo::max_model_len`, clamped to `512..=131_072`.
pub fn update_max_context_from_models(
    models: &[ModelInfo],
    pinned_max: Option<usize>,
    target: &AtomicUsize,
) {
    let resolved = pinned_max.or_else(|| {
        models
            .iter()
            .filter_map(|m| m.max_model_len)
            .map(|len| len as usize)
            .max()
    });
    if let Some(tokens) = resolved {
        target.store(tokens.clamp(512, 131_072), Ordering::Release);
    }
}

#[async_trait]
impl HeartbeatSubscriber for EngineHealthProbeSubscriber {
    fn id(&self) -> &'static str {
        "engine_health_probe"
    }

    fn cadence(&self) -> Duration {
        Duration::from_secs(15)
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(8)
    }

    async fn on_tick(&self, ctx: HeartbeatContext) -> Result<(), SubscriberError> {
        let report = self.client.health().await;
        let fallback_model = self
            .preferred_model
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let model_id = if report.state == EngineHealthState::Healthy {
            match self.client.list_models().await {
                Ok(models) => {
                    update_max_context_from_models(
                        &models,
                        self.pinned_max_context,
                        &self.effective_max_context,
                    );
                    models
                        .into_iter()
                        .map(|m| m.id.trim().to_owned())
                        .find(|id| !id.is_empty())
                        .or(fallback_model)
                }
                Err(_) => {
                    update_max_context_from_models(
                        &[],
                        self.pinned_max_context,
                        &self.effective_max_context,
                    );
                    fallback_model
                }
            }
        } else {
            update_max_context_from_models(
                &[],
                self.pinned_max_context,
                &self.effective_max_context,
            );
            fallback_model
        };

        let changed = self
            .last_state
            .lock()
            .map(|mut prev| {
                if *prev != report.state {
                    *prev = report.state.clone();
                    true
                } else {
                    false
                }
            })
            .unwrap_or(true);

        if changed {
            self.event_bus.publish(DomainEvent::EngineHealthChanged {
                state: report.state.clone(),
                latency_ms: report.latency_ms,
                error_summary: report.error_summary.clone(),
                observed_at: ctx.now,
            });
        }

        let _ = self
            .event_tx
            .send(UiEvent::EngineStatus {
                state: report.state,
                model_id,
                latency_ms: report.latency_ms,
                error_summary: report.error_summary,
            })
            .await;
        Ok(())
    }
}

/// Periodic SQLite state & dirty emotion snapshot flush subscriber (skips writes when unchanged).
pub(crate) struct StateFlushSubscriber {
    pub repo: ChatRepository,
    pub persona_mgr: Arc<PersonaManager>,
    pub active_conv: Arc<Mutex<ConversationId>>,
}

#[async_trait]
impl HeartbeatSubscriber for StateFlushSubscriber {
    fn id(&self) -> &'static str {
        "storage_state_flush"
    }

    fn cadence(&self) -> Duration {
        Duration::from_secs(5)
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(2)
    }

    async fn on_tick(&self, _ctx: HeartbeatContext) -> Result<(), SubscriberError> {
        let cid = self.active_conv.lock().ok().map(|g| *g);
        if let Some(id) = cid {
            let _ = self
                .repo
                .set_app_state("active_conversation_id", &format!("\"{id}\""))
                .await
                .map_err(|e| SubscriberError::Failed(e.to_string()))?;
        }
        let _ = self
            .persona_mgr
            .flush_active_emotion_if_dirty()
            .await
            .map_err(|e| SubscriberError::Failed(e.to_string()))?;
        Ok(())
    }
}

/// 1-second subscriber advancing the active persona's affective PAD state and updating the inspector.
pub(crate) struct EmotionTickSubscriber {
    pub persona_mgr: Arc<PersonaManager>,
    pub event_tx: mpsc::Sender<UiEvent>,
}

#[async_trait]
impl HeartbeatSubscriber for EmotionTickSubscriber {
    fn id(&self) -> &'static str {
        "emotion_tick"
    }

    fn cadence(&self) -> Duration {
        Duration::from_secs(1)
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(2)
    }

    async fn on_tick(&self, _ctx: HeartbeatContext) -> Result<(), SubscriberError> {
        let state = self.persona_mgr.tick_active_emotion();
        let _ = self.event_tx.try_send(UiEvent::EmotionStateUpdated(state));
        Ok(())
    }
}

/// 5-minute subscriber consolidating the active persona's Engram memory scope (Stage 7).
pub(crate) struct MemoryConsolidationSubscriber {
    pub persona_mgr: Arc<PersonaManager>,
    pub memory: EngramMemoryService,
    pub client: DreadnoughtClient,
    pub preferred_model: Option<String>,
    pub event_tx: mpsc::Sender<UiEvent>,
}

#[async_trait]
impl HeartbeatSubscriber for MemoryConsolidationSubscriber {
    fn id(&self) -> &'static str {
        "memory_consolidation"
    }

    fn cadence(&self) -> Duration {
        Duration::from_secs(300)
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(30)
    }

    async fn on_tick(&self, _ctx: HeartbeatContext) -> Result<(), SubscriberError> {
        let pid = self.persona_mgr.active_snapshot().persona.id;
        let llm = DreadnoughtLlmAdapter::new(self.client.clone(), self.preferred_model.clone());
        let llm_ref: Option<&dyn LlmClient> =
            if self.client.health().await.state == EngineHealthState::Healthy {
                Some(&llm)
            } else {
                None
            };
        let _res = self
            .memory
            .consolidate_persona(pid, llm_ref)
            .await
            .map_err(|e| SubscriberError::Failed(e.to_string()))?;
        if let Ok(facts) = self.memory.list_persona_facts(pid).await {
            let _ = self.event_tx.try_send(UiEvent::MemoryFactsUpdated {
                persona_id: pid,
                fact_count: facts.len(),
            });
        }
        Ok(())
    }
}

/// 10-second metadata & 2-tick stability scanner for `~/library`.
pub(crate) struct LibraryScanSubscriber {
    pub library: LibraryService,
    pub event_tx: mpsc::Sender<UiEvent>,
}

#[async_trait]
impl HeartbeatSubscriber for LibraryScanSubscriber {
    fn id(&self) -> &'static str {
        "library_metadata_scan"
    }

    fn cadence(&self) -> Duration {
        Duration::from_secs(10)
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(5)
    }

    async fn on_tick(&self, _ctx: HeartbeatContext) -> Result<(), SubscriberError> {
        let newly_ready = self
            .library
            .scan_once()
            .await
            .map_err(|e| SubscriberError::Failed(e.to_string()))?;
        if !newly_ready.is_empty()
            && let Ok(all) = self.library.list_files(None).await
        {
            let _ = self.event_tx.try_send(UiEvent::LibraryFilesUpdated(all));
        }
        Ok(())
    }
}

/// 5-minute scheduler running catch-up routine materialization, reminders, and overdue checks.
pub(crate) struct CalendarProcessorSubscriber {
    pub calendar: CalendarService,
    pub event_tx: mpsc::Sender<UiEvent>,
}

#[async_trait]
impl HeartbeatSubscriber for CalendarProcessorSubscriber {
    fn id(&self) -> &'static str {
        "calendar_processor"
    }

    fn cadence(&self) -> Duration {
        Duration::from_secs(300)
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(15)
    }

    async fn on_tick(&self, _ctx: HeartbeatContext) -> Result<(), SubscriberError> {
        let _summary = self
            .calendar
            .run_catchup_tick(Utc::now())
            .await
            .map_err(|e| SubscriberError::Failed(e.to_string()))?;
        let events = self.calendar.list_all_events().await.unwrap_or_default();
        let tasks = self.calendar.list_tasks().await.unwrap_or_default();
        let routines = self.calendar.list_routines().await.unwrap_or_default();
        let _ = self.event_tx.try_send(UiEvent::CalendarUpdated {
            events,
            tasks,
            routines,
        });
        Ok(())
    }
}

/// 5-second Attention Beacons evaluator checking calendar escalations, overdue tasks, snoozes, and TTL expiry.
pub(crate) struct BeaconEvaluatorSubscriber {
    pub beacons: BeaconService,
    pub persona_mgr: Arc<PersonaManager>,
    pub event_tx: mpsc::Sender<UiEvent>,
}

#[async_trait]
impl HeartbeatSubscriber for BeaconEvaluatorSubscriber {
    fn id(&self) -> &'static str {
        "beacon_evaluator"
    }

    fn cadence(&self) -> Duration {
        Duration::from_secs(5)
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(5)
    }

    async fn on_tick(&self, _ctx: HeartbeatContext) -> Result<(), SubscriberError> {
        let snap = self.persona_mgr.active_snapshot();
        let active_pad = Some((
            snap.persona.id,
            snap.emotion_inspector.pad[1],
            snap.emotion_inspector.pad[0],
        ));
        let summary = self
            .beacons
            .evaluate_tick(Utc::now(), active_pad)
            .await
            .map_err(|e| SubscriberError::Failed(e.to_string()))?;

        if summary.changed_count > 0 || !summary.toast_candidates.is_empty() {
            let pid = snap.persona.id;
            let items = self
                .beacons
                .list_for_persona(pid, true)
                .await
                .unwrap_or_default();
            let rules = self
                .beacons
                .list_rules_with_defaults()
                .await
                .unwrap_or_default();
            let quiet_config = self.beacons.quiet_config();
            let toast_beacon = summary.toast_candidates.into_iter().next().map(Box::new);
            let _ = self.event_tx.try_send(UiEvent::BeaconsUpdated {
                beacons: items,
                rules,
                quiet_config,
                toast_beacon,
            });
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn engine_health_probe_timeout_exceeds_connect_timeout() {
        let (tx, _rx) = mpsc::channel(4);
        let sub = EngineHealthProbeSubscriber {
            client: DreadnoughtClient::new(companion_core::EngineConfig::default()).expect("cli"),
            event_bus: EventBus::new(8),
            event_tx: tx,
            preferred_model: None,
            pinned_max_context: None,
            effective_max_context: Arc::new(AtomicUsize::new(8192)),
            last_state: Mutex::new(EngineHealthState::Unknown),
        };
        assert_eq!(sub.timeout(), Duration::from_secs(8));
    }

    fn model(id: &str, max_model_len: Option<u32>) -> ModelInfo {
        ModelInfo {
            id: id.to_owned(),
            max_model_len,
            architecture: None,
        }
    }

    #[test]
    fn update_max_context_pinned_overrides_models_and_clamps() {
        let target = AtomicUsize::new(8192);
        let models = vec![model("m1", Some(32_768))];
        update_max_context_from_models(&models, Some(16_384), &target);
        assert_eq!(target.load(Ordering::Acquire), 16_384);

        update_max_context_from_models(&models, Some(128), &target);
        assert_eq!(target.load(Ordering::Acquire), 512);

        update_max_context_from_models(&models, Some(500_000), &target);
        assert_eq!(target.load(Ordering::Acquire), 131_072);
    }

    #[test]
    fn update_max_context_uses_largest_model_len_and_clamps() {
        let target = AtomicUsize::new(8192);
        let models = vec![
            model("small", Some(4096)),
            model("large", Some(65_536)),
            model("none", None),
        ];
        update_max_context_from_models(&models, None, &target);
        assert_eq!(target.load(Ordering::Acquire), 65_536);

        update_max_context_from_models(&[model("tiny", Some(256))], None, &target);
        assert_eq!(target.load(Ordering::Acquire), 512);

        update_max_context_from_models(&[model("huge", Some(262_144))], None, &target);
        assert_eq!(target.load(Ordering::Acquire), 131_072);
    }

    #[test]
    fn update_max_context_leaves_target_unchanged_when_empty_without_pin() {
        let target = AtomicUsize::new(8192);
        update_max_context_from_models(&[], None, &target);
        assert_eq!(target.load(Ordering::Acquire), 8192);

        update_max_context_from_models(&[model("unknown", None)], None, &target);
        assert_eq!(target.load(Ordering::Acquire), 8192);
    }
}
