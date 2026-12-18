//! Conversation and persona management command handlers split out of `commands.rs`.
//!
//! 1. Responsibility: Handles New/Select/Rename/Delete conversation and Switch/Delete persona commands.
//! 2. Why it exists: Keeps `commands.rs` well below the 500-line ceiling and isolates lane-draining lifecycle transitions.
//! 3. Architectural boundaries: Async Tokio command helper; never touches GPUI threads.
//! 4. Dependencies: `companion-{core,ui}`, `crate::commands`.
//! 5. Relationships: Called by `commands::handle_ui_command`.

use companion_core::{ConversationId, PersonaId};
use companion_ui::UiEvent;

use crate::commands::{
    CommandContext, emit_conversation_reports, emit_conversation_tools, emit_err,
    emit_persona_state,
};
use crate::commands_signals::emit_signals_state;

pub(crate) async fn handle_new_conversation(ctx: &CommandContext) {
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
            .await;
        }
    }
}

pub(crate) async fn handle_select_conversation(
    conversation_id: ConversationId,
    ctx: &CommandContext,
) {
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
            .await;
        }
    }
}

pub(crate) async fn handle_rename_conversation(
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

pub(crate) async fn handle_delete_conversation(
    conversation_id: ConversationId,
    ctx: &CommandContext,
) {
    ctx.coordinator
        .cancel_and_drain_conversation(conversation_id)
        .await;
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

pub(crate) async fn handle_switch_persona(persona_id: PersonaId, ctx: &CommandContext) {
    ctx.tts.stop();
    ctx.coordinator.cancel_and_drain_all().await;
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
            emit_signals_state(&ctx.signals, &ctx.persona_mgr, &ctx.event_tx, None).await;
        }
        Err(err) => emit_err(&ctx.event_tx, format!("persona switch failed: {err}")).await,
    }
}

pub(crate) async fn handle_delete_persona(persona_id: PersonaId, ctx: &CommandContext) {
    ctx.tts.stop();
    let can_delete = ctx
        .persona_mgr
        .list_personas()
        .await
        .is_ok_and(|ps| ps.len() > 1);
    if can_delete {
        ctx.coordinator.cancel_and_drain_persona(persona_id).await;
    }
    match ctx.persona_mgr.delete_persona(persona_id).await {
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
            emit_signals_state(&ctx.signals, &ctx.persona_mgr, &ctx.event_tx, None).await;
        }
        Err(err) => emit_err(&ctx.event_tx, format!("delete persona blocked: {err}")).await,
    }
}
