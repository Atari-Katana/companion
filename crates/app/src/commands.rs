//! UI command router for conversations, persona switching, library actions, verification toggle, and probes.
//!
//! 1. Responsibility: Dispatches `UiCommand`s onto `PersonaManager`, `LibraryService`, `VerifyRepository`, and `turn_runner`.
//! 2. Why it exists: Keeps `turn_runner.rs` and `runtime.rs` cleanly decomposed below 500 lines.
//! 3. Architectural boundaries: Background Tokio worker logic; never touches GPUI threads.
//! 4. Dependencies: `tokio`, `companion-{core,context,engine,library,memory,persona,progress,storage,ui,verify}`.
//! 5. Relationships: Invoked from `crates/app/src/runtime.rs` command loop.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use companion_beacons::BeaconService;
use companion_calendar::CalendarService;
use companion_context::{CalibratedTokenCounter, PersistenceClassifier};
use companion_core::{ConversationId, TypographyConfig, VoiceMetadata};
use companion_engine::DreadnoughtClient;
use companion_library::LibraryService;
use companion_memory::EngramMemoryService;
use companion_persona::{PersonaCreateParams, PersonaManager};
use companion_progress::ProgressService;
use companion_storage::{ChatRepository, ToolRepository, VerifyRepository};
use companion_ui::{UiCommand, UiEvent};
use companion_verify::VerificationPipeline;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::commands_beacons::emit_beacons_state;
use crate::commands_calendar::handle_calendar_command;
use crate::settings_store::{persist_bool_setting, reload_typography_and_fonts};
use crate::turn_probe::probe_and_emit;
use crate::turn_runner::{ActiveStreamState, dispatch_send_message};

/// Shared runtime handles passed into UI command dispatchers.
#[derive(Clone)]
pub(crate) struct CommandContext {
    pub repo: ChatRepository,
    pub tool_repo: ToolRepository,
    pub verify_repo: VerifyRepository,
    pub client: DreadnoughtClient,
    pub progress: ProgressService,
    pub event_tx: mpsc::Sender<UiEvent>,
    pub active_streams: Arc<Mutex<HashMap<ConversationId, ActiveStreamState>>>,
    pub active_conv_slot: Arc<Mutex<ConversationId>>,
    pub persona_mgr: Arc<PersonaManager>,
    pub memory: EngramMemoryService,
    pub library: LibraryService,
    pub calendar: CalendarService,
    pub beacons: BeaconService,
    pub classifier: PersistenceClassifier,
    pub verify_pipeline: VerificationPipeline,
    pub verify_enabled: Arc<AtomicBool>,
    pub tools_enabled: Arc<AtomicBool>,
    pub model_pref: Option<String>,
    pub config_path: Option<PathBuf>,
    pub default_typography: TypographyConfig,
    pub tts: crate::tts::TtsService,
    pub pinned_max_context: Option<usize>,
    pub effective_max_context: Arc<AtomicUsize>,
    pub token_counter: CalibratedTokenCounter,
    pub shutdown: CancellationToken,
    pub bg_cancel: Arc<Mutex<CancellationToken>>,
}

/// Emits full persona roster, active persona snapshot, emotion state, and Engram fact count to the UI.
pub(crate) async fn emit_persona_state(
    persona_mgr: &PersonaManager,
    memory: &EngramMemoryService,
    event_tx: &mpsc::Sender<UiEvent>,
) {
    let snap = persona_mgr.active_snapshot();
    let personas = persona_mgr
        .list_personas()
        .await
        .unwrap_or_else(|_| vec![snap.persona.clone()]);
    let fact_count = memory
        .list_persona_facts(snap.persona.id)
        .await
        .map_or(0, |f| f.len());
    let _ = event_tx
        .send(UiEvent::PersonasUpdated {
            personas,
            active_persona: Box::new(snap.persona),
            emotion: snap.emotion_inspector,
            fact_count,
        })
        .await;
}

/// Emits persisted `VerificationReport` entries for `conversation_id` upon hydration or selection.
pub(crate) async fn emit_conversation_reports(
    verify_repo: &VerifyRepository,
    conversation_id: ConversationId,
    event_tx: &mpsc::Sender<UiEvent>,
) {
    if let Ok(reports) = verify_repo
        .list_reports_for_conversation(conversation_id)
        .await
    {
        for report in reports {
            let _ = event_tx
                .send(UiEvent::VerificationReportReady {
                    conversation_id,
                    message_id: report.message_id,
                    turn_id: None,
                    report: Box::new(report),
                })
                .await;
        }
    }
}

/// Emits persisted `ToolExecutionRecord` cards for `conversation_id` upon hydration or selection.
pub(crate) async fn emit_conversation_tools(
    tool_repo: &ToolRepository,
    conversation_id: ConversationId,
    event_tx: &mpsc::Sender<UiEvent>,
) {
    if let Ok(tools) = tool_repo.list_for_conversation(conversation_id).await {
        for rec in tools {
            let _ = event_tx.send(UiEvent::ToolExecutionUpdated(rec)).await;
        }
    }
}

/// Emits the full tracked `~/library` file list to the UI.
pub(crate) async fn emit_library_files(library: &LibraryService, event_tx: &mpsc::Sender<UiEvent>) {
    if let Ok(files) = library.list_files(None).await {
        let _ = event_tx.send(UiEvent::LibraryFilesUpdated(files)).await;
    }
}

/// Routes a single [`UiCommand`] cleanly on the background runtime.
pub(crate) async fn handle_ui_command(cmd: UiCommand, ctx: &CommandContext) {
    match cmd {
        UiCommand::SendMessage {
            conversation_id,
            text,
        } => dispatch_send_message(conversation_id, text, ctx).await,
        UiCommand::CancelGeneration { conversation_id } => {
            if let Ok(mut map) = ctx.active_streams.lock()
                && let Some(active) = map.remove(&conversation_id)
            {
                tracing::info!(message_id = %active.message_id, "Cancelling active stream");
                active.cancel.cancel();
            }
        }
        UiCommand::NewConversation => handle_new_conversation(ctx).await,
        UiCommand::SelectConversation { conversation_id } => {
            handle_select_conversation(conversation_id, ctx).await;
        }
        UiCommand::RenameConversation {
            conversation_id,
            title,
        } => handle_rename_conversation(conversation_id, title, ctx).await,
        UiCommand::DeleteConversation { conversation_id } => {
            handle_delete_conversation(conversation_id, ctx).await;
        }
        UiCommand::ReloadTypography => {
            let (config, font_blobs, warnings) =
                reload_typography_and_fonts(ctx.config_path.as_deref(), &ctx.default_typography)
                    .await;
            let _ = ctx
                .event_tx
                .send(UiEvent::TypographyUpdated {
                    config: Box::new(config),
                    font_blobs,
                    warnings,
                })
                .await;
        }
        UiCommand::CancelOperation { operation_id } => {
            let _ = ctx.progress.cancel(operation_id);
        }
        UiCommand::DismissProgressError { operation_id } => {
            ctx.progress.dismiss_error(operation_id)
        }
        UiCommand::RefreshEngine => {
            probe_and_emit(
                &ctx.client,
                &ctx.event_tx,
                &ctx.progress,
                ctx.model_pref.as_deref(),
                ctx.pinned_max_context,
                &ctx.effective_max_context,
            )
            .await;
        }
        UiCommand::SwitchPersona { persona_id } => handle_switch_persona(persona_id, ctx).await,
        UiCommand::CreatePersona {
            name,
            system_prompt,
            voice_provider,
            voice_id,
        } => {
            let params = PersonaCreateParams {
                name,
                system_prompt,
                portrait_path: None,
                voice_config: VoiceMetadata {
                    provider_label: voice_provider,
                    voice_id,
                    ..VoiceMetadata::default()
                },
                baseline_pad: [0.1, 0.0, 0.1],
                decay_rate: 0.05,
            };
            match ctx.persona_mgr.create_persona(params).await {
                Ok(_) => emit_persona_state(&ctx.persona_mgr, &ctx.memory, &ctx.event_tx).await,
                Err(err) => emit_err(&ctx.event_tx, format!("create persona failed: {err}")).await,
            }
        }
        UiCommand::UpdatePersona(persona) => match ctx.persona_mgr.update_persona(persona).await {
            Ok(()) => emit_persona_state(&ctx.persona_mgr, &ctx.memory, &ctx.event_tx).await,
            Err(err) => emit_err(&ctx.event_tx, format!("update persona failed: {err}")).await,
        },
        UiCommand::DeletePersona { persona_id } => handle_delete_persona(persona_id, ctx).await,
        UiCommand::SetVerificationEnabled(enabled) => {
            ctx.verify_enabled.store(enabled, Ordering::Release);
            persist_bool_setting(&ctx.repo, "verify_enabled", enabled).await;
            let _ = ctx
                .event_tx
                .send(UiEvent::VerificationSettingChanged(enabled))
                .await;
        }
        UiCommand::SetToolsEnabled(enabled) => {
            ctx.tools_enabled.store(enabled, Ordering::Release);
            persist_bool_setting(&ctx.repo, "tools_enabled", enabled).await;
            let _ = ctx
                .event_tx
                .send(UiEvent::ToolsSettingChanged(enabled))
                .await;
        }
        UiCommand::ScanLibraryNow => match ctx.library.scan_once().await {
            Ok(_) => emit_library_files(&ctx.library, &ctx.event_tx).await,
            Err(err) => emit_err(&ctx.event_tx, format!("library scan failed: {err}")).await,
        },
        UiCommand::IngestLibraryFile {
            file_id,
            allow_declined,
        } => {
            let pid = ctx.persona_mgr.active_snapshot().persona.id;
            let library = ctx.library.clone();
            let persona_mgr = Arc::clone(&ctx.persona_mgr);
            let memory = ctx.memory.clone();
            let event_tx = ctx.event_tx.clone();
            tokio::spawn(async move {
                match library.ingest_file(file_id, pid, allow_declined).await {
                    Ok(_) => {
                        emit_library_files(&library, &event_tx).await;
                        emit_persona_state(&persona_mgr, &memory, &event_tx).await;
                    }
                    Err(err) => emit_err(&event_tx, format!("library ingest failed: {err}")).await,
                }
            });
        }
        UiCommand::DeferLibraryFile { file_id } => {
            match ctx.library.defer_file(file_id, 24).await {
                Ok(()) => emit_library_files(&ctx.library, &ctx.event_tx).await,
                Err(err) => emit_err(&ctx.event_tx, format!("library defer failed: {err}")).await,
            }
        }
        UiCommand::DeclineLibraryFile { file_id } => {
            match ctx.library.decline_file(file_id).await {
                Ok(()) => emit_library_files(&ctx.library, &ctx.event_tx).await,
                Err(err) => emit_err(&ctx.event_tx, format!("library decline failed: {err}")).await,
            }
        }
        UiCommand::SpeakText { text } => {
            let voice = ctx.persona_mgr.active_snapshot().persona.voice_config;
            ctx.tts.speak(&text, &voice);
        }
        UiCommand::StopSpeaking => ctx.tts.stop(),
        other => handle_calendar_command(other, ctx).await,
    }
}

async fn handle_new_conversation(ctx: &CommandContext) {
    let snap = ctx.persona_mgr.active_snapshot();
    match ctx
        .repo
        .create_conversation(snap.persona.id, "New Chat")
        .await
    {
        Ok(created) => {
            if let Ok(mut g) = ctx.active_conv_slot.lock() {
                *g = created.id;
            }
            if let Ok(updated) = ctx.persona_mgr.select_conversation(created.id).await {
                let _ = ctx
                    .event_tx
                    .send(UiEvent::Hydrated {
                        persona_name: updated.persona.name,
                        conversations: updated.conversations,
                        active_conversation: updated.active_conversation,
                        messages: updated.messages,
                    })
                    .await;
            }
        }
        Err(err) => {
            emit_err(
                &ctx.event_tx,
                format!("failed to create conversation: {err}"),
            )
            .await
        }
    }
}

async fn handle_select_conversation(conversation_id: ConversationId, ctx: &CommandContext) {
    match ctx.persona_mgr.select_conversation(conversation_id).await {
        Ok(updated) => {
            if let Ok(mut g) = ctx.active_conv_slot.lock() {
                *g = updated.active_conversation;
            }
            let _ = ctx
                .event_tx
                .send(UiEvent::Hydrated {
                    persona_name: updated.persona.name,
                    conversations: updated.conversations,
                    active_conversation: updated.active_conversation,
                    messages: updated.messages,
                })
                .await;
            emit_conversation_reports(&ctx.verify_repo, conversation_id, &ctx.event_tx).await;
            emit_conversation_tools(&ctx.tool_repo, conversation_id, &ctx.event_tx).await;
        }
        Err(err) => {
            emit_err(
                &ctx.event_tx,
                format!("failed to select conversation: {err}"),
            )
            .await
        }
    }
}

async fn handle_rename_conversation(
    conversation_id: ConversationId,
    title: String,
    ctx: &CommandContext,
) {
    match ctx
        .persona_mgr
        .rename_conversation(conversation_id, &title)
        .await
    {
        Ok(updated) => {
            let persona_id = updated.persona.id;
            let _ = ctx
                .event_tx
                .send(UiEvent::ConversationsUpdated {
                    persona_id,
                    conversations: updated.conversations,
                    active_conversation: updated.active_conversation,
                })
                .await;
        }
        Err(err) => {
            emit_err(
                &ctx.event_tx,
                format!("failed to rename conversation: {err}"),
            )
            .await;
        }
    }
}

async fn handle_delete_conversation(conversation_id: ConversationId, ctx: &CommandContext) {
    if let Ok(mut map) = ctx.active_streams.lock()
        && let Some(active) = map.remove(&conversation_id)
    {
        active.cancel.cancel();
    }
    match ctx.persona_mgr.delete_conversation(conversation_id).await {
        Ok((updated, active_changed)) => {
            if active_changed {
                if let Ok(mut g) = ctx.active_conv_slot.lock() {
                    *g = updated.active_conversation;
                }
                let _ = ctx
                    .event_tx
                    .send(UiEvent::Hydrated {
                        persona_name: updated.persona.name,
                        conversations: updated.conversations,
                        active_conversation: updated.active_conversation,
                        messages: updated.messages,
                    })
                    .await;
                emit_conversation_reports(
                    &ctx.verify_repo,
                    updated.active_conversation,
                    &ctx.event_tx,
                )
                .await;
                emit_conversation_tools(&ctx.tool_repo, updated.active_conversation, &ctx.event_tx)
                    .await;
            } else {
                let persona_id = updated.persona.id;
                let _ = ctx
                    .event_tx
                    .send(UiEvent::ConversationsUpdated {
                        persona_id,
                        conversations: updated.conversations,
                        active_conversation: updated.active_conversation,
                    })
                    .await;
            }
        }
        Err(err) => {
            emit_err(
                &ctx.event_tx,
                format!("failed to delete conversation: {err}"),
            )
            .await;
        }
    }
}

async fn handle_switch_persona(persona_id: companion_core::PersonaId, ctx: &CommandContext) {
    if let Ok(mut map) = ctx.active_streams.lock() {
        for (_, stream) in map.drain() {
            stream.cancel.cancel();
        }
    }
    match ctx.persona_mgr.switch_persona(persona_id).await {
        Ok(snap) => {
            let cid = snap.active_conversation;
            if let Ok(mut g) = ctx.active_conv_slot.lock() {
                *g = cid;
            }
            let _ = ctx
                .event_tx
                .send(UiEvent::Hydrated {
                    persona_name: snap.persona.name.clone(),
                    conversations: snap.conversations,
                    active_conversation: cid,
                    messages: snap.messages,
                })
                .await;
            emit_conversation_reports(&ctx.verify_repo, cid, &ctx.event_tx).await;
            emit_conversation_tools(&ctx.tool_repo, cid, &ctx.event_tx).await;
            emit_persona_state(&ctx.persona_mgr, &ctx.memory, &ctx.event_tx).await;
            emit_beacons_state(&ctx.beacons, &ctx.persona_mgr, &ctx.event_tx, None).await;
        }
        Err(err) => emit_err(&ctx.event_tx, format!("persona switch failed: {err}")).await,
    }
}

async fn handle_delete_persona(persona_id: companion_core::PersonaId, ctx: &CommandContext) {
    let was_active = ctx.persona_mgr.active_snapshot().persona.id == persona_id;
    let can_delete = ctx
        .persona_mgr
        .list_personas()
        .await
        .is_ok_and(|ps| ps.len() > 1);
    if was_active
        && can_delete
        && let Ok(mut map) = ctx.active_streams.lock()
    {
        for (_, stream) in map.drain() {
            stream.cancel.cancel();
        }
    }
    match ctx.persona_mgr.delete_persona(persona_id).await {
        Ok(snap) => {
            if was_active && let Ok(mut map) = ctx.active_streams.lock() {
                for (_, stream) in map.drain() {
                    stream.cancel.cancel();
                }
            }
            let cid = snap.active_conversation;
            if let Ok(mut g) = ctx.active_conv_slot.lock() {
                *g = cid;
            }
            let _ = ctx
                .event_tx
                .send(UiEvent::Hydrated {
                    persona_name: snap.persona.name.clone(),
                    conversations: snap.conversations,
                    active_conversation: cid,
                    messages: snap.messages,
                })
                .await;
            emit_conversation_reports(&ctx.verify_repo, cid, &ctx.event_tx).await;
            emit_conversation_tools(&ctx.tool_repo, cid, &ctx.event_tx).await;
            emit_persona_state(&ctx.persona_mgr, &ctx.memory, &ctx.event_tx).await;
            emit_beacons_state(&ctx.beacons, &ctx.persona_mgr, &ctx.event_tx, None).await;
        }
        Err(err) => emit_err(&ctx.event_tx, format!("delete persona blocked: {err}")).await,
    }
}

async fn emit_err(event_tx: &mpsc::Sender<UiEvent>, error: String) {
    let _ = event_tx
        .send(UiEvent::StreamError {
            conversation_id: None,
            message_id: None,
            turn_id: None,
            final_content: None,
            final_reasoning: None,
            error,
        })
        .await;
}
