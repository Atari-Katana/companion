//! Heartbeat subscriber registration and startup snapshot emission split from `runtime.rs`.
//!
//! 1. Responsibility: Wires `HeartbeatService` subscribers and emits initial state/probes cleanly.
//! 2. Why it exists: Keeps `runtime.rs` concise and well under the 500-line ceiling.
//! 3. Architectural boundaries: Application startup wiring helper.
//! 4. Dependencies: `tokio`, `companion-{autotune,beacons,calendar,core,engine,heartbeat,library,memory,persona,progress,storage,ui}`.
//! 5. Relationships: Called once from `AppRuntime::start_with_config_path`.

use std::sync::atomic::AtomicUsize;
use std::sync::{Arc, Mutex};

use companion_autotune::{AutotuneHeartbeatSubscriber, CompanionAutotuner, PersistProfileCallback};
use companion_beacons::BeaconService;
use companion_calendar::CalendarService;
use companion_core::{AppConfig, ConversationId, EngineHealthState, EventBus};
use companion_engine::DreadnoughtClient;
use companion_heartbeat::HeartbeatService;
use companion_library::LibraryService;
use companion_memory::EngramMemoryService;
use companion_persona::PersonaManager;
use companion_progress::ProgressService;
use companion_storage::{ChatRepository, ToolRepository, VerifyRepository};
use companion_ui::UiEvent;
use tokio::runtime::Runtime;
use tokio::sync::mpsc;

use crate::commands::{
    emit_conversation_reports, emit_conversation_tools, emit_library_files, emit_persona_state,
};
use crate::commands_beacons::emit_beacons_state;
use crate::commands_calendar::emit_calendar_state;
use crate::settings_store::persist_autotune_profile;
use crate::subscribers::{
    BeaconEvaluatorSubscriber, CalendarProcessorSubscriber, EmotionTickSubscriber,
    EngineHealthProbeSubscriber, LibraryScanSubscriber, MemoryConsolidationSubscriber,
    StateFlushSubscriber,
};
use crate::turn_probe::probe_and_emit;

#[allow(clippy::too_many_arguments)]
pub(crate) fn register_heartbeat_subscribers(
    heartbeat: &HeartbeatService,
    autotuner: &Arc<CompanionAutotuner>,
    event_bus: &EventBus,
    repo: &ChatRepository,
    client: &DreadnoughtClient,
    event_tx: &mpsc::Sender<UiEvent>,
    config: &AppConfig,
    pinned_max_context: Option<usize>,
    effective_max_context: &Arc<AtomicUsize>,
    persona_mgr: &Arc<PersonaManager>,
    memory: &EngramMemoryService,
    library: &LibraryService,
    calendar: &CalendarService,
    beacons: &BeaconService,
) {
    let persist_repo = repo.clone();
    let persist_cb: PersistProfileCallback = Arc::new(move |json: String| {
        let repo_c = persist_repo.clone();
        Box::pin(async move {
            persist_autotune_profile(&repo_c, &json).await;
        })
    });
    heartbeat.register(Arc::new(AutotuneHeartbeatSubscriber::new(
        Arc::clone(autotuner),
        event_bus.clone(),
        Some(persist_cb),
    )));
    heartbeat.register(Arc::new(EngineHealthProbeSubscriber {
        client: client.clone(),
        event_bus: event_bus.clone(),
        event_tx: event_tx.clone(),
        preferred_model: config.engine.model_id.clone(),
        pinned_max_context,
        effective_max_context: Arc::clone(effective_max_context),
        last_state: Mutex::new(EngineHealthState::Unknown),
    }));
    heartbeat.register(Arc::new(StateFlushSubscriber {
        persona_mgr: Arc::clone(persona_mgr),
    }));
    heartbeat.register(Arc::new(EmotionTickSubscriber {
        persona_mgr: Arc::clone(persona_mgr),
        event_tx: event_tx.clone(),
    }));
    heartbeat.register(Arc::new(MemoryConsolidationSubscriber {
        persona_mgr: Arc::clone(persona_mgr),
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
        persona_mgr: Arc::clone(persona_mgr),
        event_tx: event_tx.clone(),
    }));
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn spawn_startup_hydrations_and_probe(
    tokio_rt: &Runtime,
    persona_mgr: &Arc<PersonaManager>,
    memory: &EngramMemoryService,
    library: &LibraryService,
    calendar: &CalendarService,
    beacons: &BeaconService,
    verify_repo: &VerifyRepository,
    tool_repo: &ToolRepository,
    client: &DreadnoughtClient,
    progress: &ProgressService,
    event_tx: &mpsc::Sender<UiEvent>,
    init_cid: ConversationId,
    model_pref: Option<String>,
    pinned_max_context: Option<usize>,
    effective_max_context: &Arc<AtomicUsize>,
) {
    let pm = Arc::clone(persona_mgr);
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

    let client_c = client.clone();
    let event_tx_c = event_tx.clone();
    let progress_c = progress.clone();
    let eff_max_c = Arc::clone(effective_max_context);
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
