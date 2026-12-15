//! Background Tokio runtime orchestrator bridging Dreadnought, SQLite, Memory, Persona, Library, CoV, and Heartbeat.
//!
//! 1. Responsibility: Owns the Tokio runtime, SQLite pool, HTTP client, Engram memory, PersonaManager, Library, CoV, and heartbeat.
//! 2. Why it exists: Strictly isolates all async I/O and persistence from the GPUI main/render thread.
//! 3. Architectural boundaries: Application service orchestrator; delegates commands to `commands.rs` and turns to `turn_runner.rs`.
//! 4. Dependencies: `tokio`, `tokio-util`, `companion-{core,context,engine,heartbeat,library,memory,persona,progress,storage,ui,verify}`.
//! 5. Relationships: Created in `main.rs` and tests; passes `UiBridge` to `gui.rs`.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use companion_autotune::{AutotuneHeartbeatSubscriber, CompanionAutotuner, PersistProfileCallback};
use companion_beacons::BeaconService;
use companion_calendar::CalendarService;
use companion_context::{CalibratedTokenCounter, PersistenceClassifier};
use companion_core::tuning::install_tuning;
use companion_core::{AppConfig, ConversationId, EngineHealthState, EventBus};
use companion_engine::DreadnoughtClient;
use companion_heartbeat::HeartbeatService;
use companion_library::LibraryService;
use companion_memory::EngramMemoryService;
use companion_persona::PersonaManager;
use companion_progress::ProgressService;
use companion_storage::{ChatRepository, Database, ToolRepository, VerifyRepository};
use companion_ui::{UiBridge, UiCommand, UiEvent};
use companion_verify::VerificationPipeline;
use tokio::runtime::Runtime;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::commands::{
    CommandContext, emit_conversation_reports, emit_conversation_tools, emit_library_files,
    emit_persona_state, handle_ui_command,
};
use crate::commands_beacons::{emit_beacons_state, spawn_beacon_event_listener};
use crate::commands_calendar::emit_calendar_state;
use crate::settings_store::{
    load_autotune_profile, load_restored_settings, persist_autotune_profile,
};
use crate::subscribers::{
    BeaconEvaluatorSubscriber, CalendarProcessorSubscriber, EmotionTickSubscriber,
    EngineHealthProbeSubscriber, LibraryScanSubscriber, MemoryConsolidationSubscriber,
    StateFlushSubscriber,
};
use crate::turn_probe::probe_and_emit;
use crate::turn_runner::ActiveStreamState;

/// Complete background application runtime executing on a dedicated multi-threaded Tokio pool.
pub struct AppRuntime {
    tokio_rt: Runtime,
    shutdown: CancellationToken,
    event_bus: EventBus,
    progress: ProgressService,
    heartbeat: HeartbeatService,
    heartbeat_handle: Option<tokio::task::JoinHandle<()>>,
    client: DreadnoughtClient,
    repo: ChatRepository,
    verify_repo: VerifyRepository,
    memory: EngramMemoryService,
    library: LibraryService,
    calendar: CalendarService,
    beacons: BeaconService,
    persona_mgr: Arc<PersonaManager>,
    autotuner: Arc<CompanionAutotuner>,
    db: Option<Database>,
    config: AppConfig,
}

impl AppRuntime {
    /// Boots SQLite (WAL + integrity check + migrations), Engram, PersonaManager, Library, CoV, Heartbeat, and ProgressService.
    /// Returns the initialized runtime and a [`UiBridge`] for GPUI or test consumers.
    pub fn start(config: AppConfig) -> Result<(Self, UiBridge), String> {
        Self::start_with_config_path(config, None)
    }

    /// Boots the runtime while tracking the source `config_path` for non-blocking typography reloads.
    pub fn start_with_config_path(
        config: AppConfig,
        config_path: Option<PathBuf>,
    ) -> Result<(Self, UiBridge), String> {
        ensure_dir(&config.library_dir)?;
        ensure_dir(&config.typography.fonts_dir)?;

        let tokio_rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(4)
            .enable_all()
            .thread_name("companion-tokio")
            .build()
            .map_err(|e| format!("failed to start Tokio runtime: {e}"))?;

        let shutdown = CancellationToken::new();
        let event_bus = EventBus::new(256);
        let progress =
            ProgressService::new(config.progress.visibility_threshold_ms, event_bus.clone());
        let client = DreadnoughtClient::new(config.engine.clone())
            .map_err(|e| format!("failed to build DreadnoughtClient: {e}"))?;

        let (cmd_tx, mut cmd_rx) = mpsc::channel::<UiCommand>(128);
        let (event_tx, event_rx) = mpsc::channel::<UiEvent>(512);

        let (
            db,
            repo,
            tool_repo,
            verify_repo,
            memory,
            persona_mgr,
            library,
            calendar,
            beacons,
            restored,
        ) = tokio_rt.block_on(async {
            let db = Database::open(
                &config.storage.database_path,
                config.storage.busy_timeout_ms,
            )
            .await
            .map_err(|e| format!("SQLite startup failed: {e}"))?;
            let repo = ChatRepository::new(db.clone());
            let tool_repo = ToolRepository::new(db.clone());
            let verify_repo = VerifyRepository::new(db.clone());
            let http_embed_url = std::env::var("COMPANION_EMBEDDING_URL").ok();
            let memory =
                EngramMemoryService::open_production(&db, event_bus.clone(), http_embed_url)
                    .await
                    .map_err(|e| format!("Engram initialization failed: {e}"))?;
            let persona_mgr = Arc::new(
                PersonaManager::initialize(&db, memory.clone(), event_bus.clone())
                    .await
                    .map_err(|e| format!("PersonaManager initialization failed: {e}"))?,
            );
            let library = LibraryService::new(
                config.library_dir.clone(),
                &db,
                memory.clone(),
                progress.clone(),
                event_bus.clone(),
            );
            let restored = load_restored_settings(&repo, &config).await;
            if let Some(profile) = load_autotune_profile(&repo).await {
                install_tuning(profile);
            }
            let beacons = BeaconService::new(&db, event_bus.clone(), restored.quiet.clone());
            spawn_beacon_event_listener(
                event_bus.clone(),
                beacons.clone(),
                Arc::clone(&persona_mgr),
                event_tx.clone(),
                shutdown.clone(),
            );
            let calendar = CalendarService::new(&db, event_bus.clone());
            if let Err(err) = calendar.run_catchup_tick(chrono::Utc::now()).await {
                tracing::warn!(%err, "Initial calendar catch-up tick failed");
            }
            if let Err(err) = beacons.reconcile_startup(chrono::Utc::now()).await {
                tracing::warn!(%err, "Initial Attention Beacons reconciliation failed");
            }

            Ok::<_, String>((
                db,
                repo,
                tool_repo,
                verify_repo,
                memory,
                persona_mgr,
                library,
                calendar,
                beacons,
                restored,
            ))
        })?;

        let verify_pipeline = VerificationPipeline::new(
            config.verify.clone(),
            client.clone(),
            memory.clone(),
            event_bus.clone(),
        );
        let verify_enabled = Arc::new(AtomicBool::new(restored.verify_enabled));
        let tools_enabled = Arc::new(AtomicBool::new(restored.tools_enabled));

        let initial_snap = persona_mgr.active_snapshot();
        let active_conv_slot = Arc::new(Mutex::new(initial_snap.active_conversation));

        let pinned_max_context = config.engine.max_context_tokens;
        let effective_max_context = Arc::new(AtomicUsize::new(
            pinned_max_context.unwrap_or(8192).clamp(512, 131_072),
        ));
        let token_counter = CalibratedTokenCounter::new();
        let tts = crate::tts::TtsService::new(config.engine.tts_base_url.clone());

        let autotuner = Arc::new(CompanionAutotuner::new());
        let persist_repo = repo.clone();
        let persist_cb: PersistProfileCallback = Arc::new(move |json: String| {
            let repo_c = persist_repo.clone();
            Box::pin(async move {
                persist_autotune_profile(&repo_c, &json).await;
            })
        });
        let heartbeat = HeartbeatService::new(shutdown.clone());
        heartbeat.register(Arc::new(AutotuneHeartbeatSubscriber::new(
            Arc::clone(&autotuner),
            event_bus.clone(),
            Some(persist_cb),
        )));
        heartbeat.register(Arc::new(EngineHealthProbeSubscriber {
            client: client.clone(),
            event_bus: event_bus.clone(),
            event_tx: event_tx.clone(),
            preferred_model: config.engine.model_id.clone(),
            pinned_max_context,
            effective_max_context: Arc::clone(&effective_max_context),
            last_state: Mutex::new(EngineHealthState::Unknown),
        }));
        heartbeat.register(Arc::new(StateFlushSubscriber {
            repo: repo.clone(),
            persona_mgr: Arc::clone(&persona_mgr),
            active_conv: Arc::clone(&active_conv_slot),
        }));
        heartbeat.register(Arc::new(EmotionTickSubscriber {
            persona_mgr: Arc::clone(&persona_mgr),
            event_tx: event_tx.clone(),
        }));
        heartbeat.register(Arc::new(MemoryConsolidationSubscriber {
            persona_mgr: Arc::clone(&persona_mgr),
            memory: memory.clone(),
            client: client.clone(),
            preferred_model: config.engine.model_id.clone(),
            event_tx: event_tx.clone(),
        }));
        heartbeat.register(Arc::new(LibraryScanSubscriber {
            library: library.clone(),
            event_tx: event_tx.clone(),
        }));
        heartbeat.register(Arc::new(CalendarProcessorSubscriber {
            calendar: calendar.clone(),
            event_tx: event_tx.clone(),
        }));
        heartbeat.register(Arc::new(BeaconEvaluatorSubscriber {
            beacons: beacons.clone(),
            persona_mgr: Arc::clone(&persona_mgr),
            event_tx: event_tx.clone(),
        }));

        let heartbeat_handle = tokio_rt.enter().tap(|| {
            let hb = heartbeat.spawn();
            drop(progress.spawn_monitor(shutdown.clone()));
            hb
        });

        let init_cid = initial_snap.active_conversation;
        let _ = event_tx.try_send(UiEvent::Hydrated {
            persona_name: initial_snap.persona.name.clone(),
            conversations: initial_snap.conversations,
            active_conversation: init_cid,
            messages: initial_snap.messages,
        });
        let _ = event_tx.try_send(UiEvent::VerificationSettingChanged(restored.verify_enabled));
        let _ = event_tx.try_send(UiEvent::ToolsSettingChanged(restored.tools_enabled));

        {
            let pm = Arc::clone(&persona_mgr);
            let mem = memory.clone();
            let lib = library.clone();
            let cal = calendar.clone();
            let bcn = beacons.clone();
            let vrepo = verify_repo.clone();
            let trepo = tool_repo.clone();
            let tx = event_tx.clone();
            tokio_rt.spawn(async move {
                emit_persona_state(&pm, &mem, &tx).await;
                emit_library_files(&lib, &tx).await;
                emit_calendar_state(&cal, &tx).await;
                emit_beacons_state(&bcn, &pm, &tx, None).await;
                emit_conversation_reports(&vrepo, init_cid, &tx).await;
                emit_conversation_tools(&trepo, init_cid, &tx).await;
            });
        }

        {
            let client_c = client.clone();
            let event_tx_c = event_tx.clone();
            let progress_c = progress.clone();
            let model_pref = config.engine.model_id.clone();
            let eff_max_c = Arc::clone(&effective_max_context);
            tokio_rt.spawn(async move {
                probe_and_emit(
                    &client_c,
                    &event_tx_c,
                    &progress_c,
                    model_pref.as_deref(),
                    pinned_max_context,
                    &eff_max_c,
                )
                .await;
            });
        }

        {
            let bg_cancel = Arc::new(Mutex::new(shutdown.child_token()));
            let ctx = CommandContext {
                repo: repo.clone(),
                tool_repo,
                verify_repo: verify_repo.clone(),
                client: client.clone(),
                progress: progress.clone(),
                event_tx: event_tx.clone(),
                active_streams: Arc::new(Mutex::new(
                    HashMap::<ConversationId, ActiveStreamState>::new(),
                )),
                active_conv_slot: Arc::clone(&active_conv_slot),
                persona_mgr: Arc::clone(&persona_mgr),
                memory: memory.clone(),
                library: library.clone(),
                calendar: calendar.clone(),
                beacons: beacons.clone(),
                classifier: PersistenceClassifier,
                verify_pipeline,
                verify_enabled,
                tools_enabled,
                model_pref: config.engine.model_id.clone(),
                config_path,
                default_typography: config.typography.clone(),
                tts,
                pinned_max_context,
                effective_max_context,
                token_counter,
                shutdown: shutdown.clone(),
                bg_cancel,
            };
            let shutdown_c = shutdown.clone();
            tokio_rt.spawn(async move {
                loop {
                    tokio::select! {
                        biased;
                        _ = shutdown_c.cancelled() => break,
                        cmd_opt = cmd_rx.recv() => {
                            let Some(cmd) = cmd_opt else { break; };
                            handle_ui_command(cmd, &ctx).await;
                        }
                    }
                }
            });
        }

        let bridge = UiBridge {
            cmd_tx,
            event_rx: Some(event_rx),
            progress_rx: progress.subscribe(),
            heartbeat_rx: heartbeat.diagnostics(),
            typography: config.typography.clone(),
        };

        Ok((
            Self {
                tokio_rt,
                shutdown,
                event_bus,
                progress,
                heartbeat,
                heartbeat_handle: Some(heartbeat_handle),
                client,
                repo,
                verify_repo,
                memory,
                library,
                calendar,
                beacons,
                persona_mgr,
                autotuner,
                db: Some(db),
                config,
            },
            bridge,
        ))
    }

    /// Returns a reference to the active [`AppConfig`].
    #[must_use]
    pub const fn config(&self) -> &AppConfig {
        &self.config
    }

    /// Returns a reference to the [`HeartbeatService`].
    #[must_use]
    pub const fn heartbeat(&self) -> &HeartbeatService {
        &self.heartbeat
    }

    /// Returns a reference to the [`ProgressService`].
    #[must_use]
    pub const fn progress(&self) -> &ProgressService {
        &self.progress
    }

    /// Returns a reference to the [`EventBus`].
    #[must_use]
    pub const fn event_bus(&self) -> &EventBus {
        &self.event_bus
    }

    /// Returns a reference to the [`DreadnoughtClient`].
    #[must_use]
    pub const fn client(&self) -> &DreadnoughtClient {
        &self.client
    }

    /// Returns a reference to the [`ChatRepository`].
    #[must_use]
    pub const fn repo(&self) -> &ChatRepository {
        &self.repo
    }

    /// Returns a reference to [`EngramMemoryService`].
    #[must_use]
    pub const fn memory(&self) -> &EngramMemoryService {
        &self.memory
    }

    /// Returns a reference to [`LibraryService`].
    #[must_use]
    pub const fn library(&self) -> &LibraryService {
        &self.library
    }

    /// Returns a reference to [`CalendarService`].
    #[must_use]
    pub const fn calendar(&self) -> &CalendarService {
        &self.calendar
    }

    /// Returns a reference to [`BeaconService`].
    #[must_use]
    pub const fn beacons(&self) -> &BeaconService {
        &self.beacons
    }

    /// Returns a reference to [`VerifyRepository`].
    #[must_use]
    pub const fn verify_repo(&self) -> &VerifyRepository {
        &self.verify_repo
    }

    /// Returns the shared [`PersonaManager`].
    #[must_use]
    pub fn persona_manager(&self) -> &Arc<PersonaManager> {
        &self.persona_mgr
    }

    /// Returns the shared closed-loop [`CompanionAutotuner`] (fires every 5 heartbeats).
    #[must_use]
    pub fn autotuner(&self) -> Arc<CompanionAutotuner> {
        Arc::clone(&self.autotuner)
    }

    /// Executes an async future on the managed Tokio runtime (useful for integration verification).
    pub fn block_on<F: std::future::Future>(&self, fut: F) -> F::Output {
        self.tokio_rt.block_on(fut)
    }

    /// Cancels background tasks, awaits heartbeat drain, flushes emotion snapshot, and closes SQLite WAL cleanly.
    pub fn shutdown(mut self) {
        self.shutdown.cancel();
        if let Some(hb_handle) = self.heartbeat_handle.take() {
            let _ = self.tokio_rt.block_on(hb_handle);
        }
        let pm = Arc::clone(&self.persona_mgr);
        self.tokio_rt.block_on(async move {
            let _ = pm.flush_active_emotion_if_dirty().await;
        });
        if let Some(db) = self.db.take() {
            self.tokio_rt.block_on(async move {
                db.close().await;
            });
        }
        self.tokio_rt.shutdown_timeout(Duration::from_secs(2));
    }
}

trait EnterTap {
    fn tap<R, F: FnOnce() -> R>(self, f: F) -> R;
}
impl EnterTap for tokio::runtime::EnterGuard<'_> {
    fn tap<R, F: FnOnce() -> R>(self, f: F) -> R {
        let out = f();
        drop(self);
        out
    }
}

fn ensure_dir(path: &std::path::Path) -> Result<(), String> {
    std::fs::create_dir_all(path)
        .map_err(|e| format!("failed to create directory {}: {e}", path.display()))
}
