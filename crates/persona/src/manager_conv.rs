//! Conversation rename and deletion operations scoped to the active persona.
//!
//! 1. Responsibility: Implements persona-scoped `rename_conversation` and `delete_conversation` on `PersonaManager`.
//! 2. Why it exists: Keeps `crates/persona/src/manager.rs` comfortably under the 500-line ceiling.
//! 3. Architectural boundaries: Submodule of `PersonaManager`; enforces `switch_lock` and ownership invariants.
//! 4. Dependencies: `companion-core`, `companion-storage`.
//! 5. Relationships: Invoked by `crates/app/src/commands.rs`.

use companion_core::ConversationId;
use companion_storage::StorageError;

use crate::error::PersonaError;
use crate::manager::{
    ActivePersonaSnapshot, PersonaManager, conv_cursor_key, snapshot_from_session,
};

impl PersonaManager {
    /// Renames `conversation_id` if it belongs to the currently active persona.
    pub async fn rename_conversation(
        &self,
        conversation_id: ConversationId,
        title: &str,
    ) -> Result<ActivePersonaSnapshot, PersonaError> {
        let trimmed = title.trim();
        if trimmed.is_empty() {
            return Err(PersonaError::Storage(StorageError::InvalidOperation(
                "conversation title must not be empty".to_owned(),
            )));
        }
        let _guard = self.switch_lock.lock().await;
        let pid = self.active.read().expect("active persona lock").persona.id;
        self.chat_repo
            .rename_conversation_for_persona(pid, conversation_id, trimmed)
            .await?;
        let convs = self.chat_repo.list_conversations(pid).await?;
        let mut act = self.active.write().expect("active persona lock");
        act.conversations = convs;
        Ok(snapshot_from_session(&act))
    }

    /// Deletes `conversation_id` if it belongs to the active persona, creating `"General"` only if 0 remain.
    /// Returns `(snapshot, active_changed)` where `active_changed` is true only when the deleted thread was active.
    pub async fn delete_conversation(
        &self,
        conversation_id: ConversationId,
    ) -> Result<(ActivePersonaSnapshot, bool), PersonaError> {
        let _guard = self.switch_lock.lock().await;
        let (pid, old_active) = {
            let act = self.active.read().expect("active persona lock");
            (act.persona.id, act.active_conversation)
        };
        self.chat_repo
            .delete_conversation(pid, conversation_id)
            .await?;

        let mut convs = self.chat_repo.list_conversations(pid).await?;
        if convs.is_empty() {
            convs.push(self.chat_repo.create_conversation(pid, "General").await?);
        }

        let active_changed = old_active == conversation_id;
        if active_changed {
            let next_active = convs[0].id;
            let _ = self
                .chat_repo
                .set_app_state("active_conversation_id", &format!("\"{next_active}\""))
                .await?;
            let _ = self
                .chat_repo
                .set_app_state(&conv_cursor_key(pid), &format!("\"{next_active}\""))
                .await?;
            let msgs = self.chat_repo.list_messages(next_active).await?;
            let mut act = self.active.write().expect("active persona lock");
            act.conversations = convs;
            act.active_conversation = next_active;
            act.messages = msgs;
            Ok((snapshot_from_session(&act), true))
        } else {
            let mut act = self.active.write().expect("active persona lock");
            act.conversations = convs;
            Ok((snapshot_from_session(&act), false))
        }
    }
}
