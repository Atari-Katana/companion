//! Transactional SQLite repository for personas, conversations, messages, and app state.
//!
//! 1. Responsibility: Persists and queries conversations, separated reasoning/content messages, and `app_state`.
//! 2. Why it exists: Centralizes SQL queries and guarantees anti-redundant-write semantics.
//! 3. Architectural boundaries: Infrastructure repository; maps SQLite rows to `companion-core` domain records.
//! 4. Dependencies: `sqlx`, `chrono`, `uuid`, `companion-core`, `crate::Database`.
//! 5. Relationships: Called by `crates/app` runtime and verified by `persistence_tests`.

use chrono::{DateTime, Utc};
use companion_core::{
    ConversationId, ConversationRecord, MessageId, MessageRecord, MessageRole, MessageStatus,
    PersonaId,
};
use sqlx::Row;

use crate::error::StorageError;
use crate::pool::Database;

/// Repository handling transactional persistence for chat state.
#[derive(Debug, Clone)]
pub struct ChatRepository {
    db: Database,
}

impl ChatRepository {
    /// Creates a repository backed by `db`.
    #[must_use]
    pub fn new(db: Database) -> Self {
        Self { db }
    }

    /// Ensures at least one default persona exists and returns its [`PersonaId`].
    pub async fn ensure_default_persona(&self) -> Result<PersonaId, StorageError> {
        if let Some(existing) = self.get_app_state("active_persona_id").await?
            && let Ok(parsed) = existing.trim_matches('"').parse::<PersonaId>()
        {
            let exists: Option<String> =
                sqlx::query_scalar("SELECT id FROM personas WHERE id = ?1;")
                    .bind(parsed.to_string())
                    .fetch_optional(self.db.pool())
                    .await?;
            if exists.is_some() {
                return Ok(parsed);
            }
        }

        if let Some(first_id) = sqlx::query_scalar::<_, String>(
            "SELECT id FROM personas ORDER BY created_at ASC LIMIT 1;",
        )
        .fetch_optional(self.db.pool())
        .await?
        {
            let pid: PersonaId =
                first_id
                    .parse()
                    .map_err(|e: uuid::Error| StorageError::CorruptData {
                        field: "personas.id",
                        details: e.to_string(),
                    })?;
            self.set_app_state("active_persona_id", &format!("\"{pid}\""))
                .await?;
            return Ok(pid);
        }

        let pid = PersonaId::new();
        let now = Utc::now().to_rfc3339();
        let mut tx = self.db.pool().begin().await?;
        sqlx::query(
            "INSERT INTO personas (id, schema_version, name, system_prompt, portrait_path, voice_config_json, created_at, updated_at)
             VALUES (?1, 1, ?2, ?3, NULL, '{}', ?4, ?4);",
        )
        .bind(pid.to_string())
        .bind(companion_core::DEFAULT_PERSONA_NAME)
        .bind(companion_core::CLARA_CANONICAL_PERSONA_KERNEL)
        .bind(&now)
        .execute(&mut *tx)
        .await?;

        sqlx::query(
            "INSERT INTO app_state (key, value_json, updated_at) VALUES ('active_persona_id', ?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value_json = excluded.value_json, updated_at = excluded.updated_at;",
        )
        .bind(format!("\"{pid}\""))
        .bind(&now)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(pid)
    }

    /// Reads an `app_state` JSON value by key.
    pub async fn get_app_state(&self, key: &str) -> Result<Option<String>, StorageError> {
        let val =
            sqlx::query_scalar::<_, String>("SELECT value_json FROM app_state WHERE key = ?1;")
                .bind(key)
                .fetch_optional(self.db.pool())
                .await?;
        Ok(val)
    }

    /// Writes an `app_state` JSON value only if it differs from the currently persisted value.
    /// Returns `true` if a write was executed, `false` if skipped because state was unchanged.
    pub async fn set_app_state(&self, key: &str, value_json: &str) -> Result<bool, StorageError> {
        if let Some(current) = self.get_app_state(key).await?
            && current == value_json
        {
            return Ok(false);
        }
        let now = Utc::now().to_rfc3339();
        sqlx::query(
            "INSERT INTO app_state (key, value_json, updated_at) VALUES (?1, ?2, ?3)
             ON CONFLICT(key) DO UPDATE SET value_json = excluded.value_json, updated_at = excluded.updated_at;",
        )
        .bind(key)
        .bind(value_json)
        .bind(now)
        .execute(self.db.pool())
        .await?;
        Ok(true)
    }

    /// Creates a new conversation owned by `persona_id`.
    pub async fn create_conversation(
        &self,
        persona_id: PersonaId,
        title: impl Into<String>,
    ) -> Result<ConversationRecord, StorageError> {
        let now = Utc::now();
        let rec = ConversationRecord {
            id: ConversationId::new(),
            persona_id,
            title: title.into(),
            created_at: now,
            updated_at: now,
        };
        let now_str = now.to_rfc3339();
        sqlx::query(
            "INSERT INTO conversations (id, persona_id, title, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5);",
        )
        .bind(rec.id.to_string())
        .bind(rec.persona_id.to_string())
        .bind(&rec.title)
        .bind(&now_str)
        .bind(&now_str)
        .execute(self.db.pool())
        .await?;
        Ok(rec)
    }

    /// Lists all conversations for `persona_id`, ordered most recently updated first.
    pub async fn list_conversations(
        &self,
        persona_id: PersonaId,
    ) -> Result<Vec<ConversationRecord>, StorageError> {
        let rows = sqlx::query(
            "SELECT id, persona_id, title, created_at, updated_at
             FROM conversations
             WHERE persona_id = ?1
             ORDER BY updated_at DESC;",
        )
        .bind(persona_id.to_string())
        .fetch_all(self.db.pool())
        .await?;

        rows.into_iter()
            .map(|r| {
                let id_str: String = r.try_get(0)?;
                let pid_str: String = r.try_get(1)?;
                let title: String = r.try_get(2)?;
                let created_str: String = r.try_get(3)?;
                let updated_str: String = r.try_get(4)?;
                Ok(ConversationRecord {
                    id: id_str
                        .parse()
                        .map_err(|e: uuid::Error| StorageError::CorruptData {
                            field: "conversations.id",
                            details: e.to_string(),
                        })?,
                    persona_id: pid_str.parse().map_err(|e: uuid::Error| {
                        StorageError::CorruptData {
                            field: "conversations.persona_id",
                            details: e.to_string(),
                        }
                    })?,
                    title,
                    created_at: parse_rfc3339("conversations.created_at", &created_str)?,
                    updated_at: parse_rfc3339("conversations.updated_at", &updated_str)?,
                })
            })
            .collect()
    }

    /// Inserts a new message and updates parent conversation `updated_at` transactionally.
    pub async fn insert_message(&self, msg: &MessageRecord) -> Result<(), StorageError> {
        let now_str = msg.created_at.to_rfc3339();
        let cid_str = msg.conversation_id.to_string();
        let mut tx = self.db.pool().begin().await?;
        let res = sqlx::query(
            "INSERT INTO messages (id, conversation_id, persona_id, role, content, reasoning_content, status, token_count, created_at)
             SELECT ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9
             WHERE EXISTS (SELECT 1 FROM conversations WHERE id = ?2 AND persona_id = ?3);",
        )
        .bind(msg.id.to_string())
        .bind(&cid_str)
        .bind(msg.persona_id.to_string())
        .bind(msg.role.as_str())
        .bind(&msg.content)
        .bind(&msg.reasoning_content)
        .bind(msg.status.as_str())
        .bind(msg.token_count.map(i64::from))
        .bind(&now_str)
        .execute(&mut *tx)
        .await?;
        if res.rows_affected() == 0 {
            return Err(StorageError::InvalidOperation(format!(
                "conversation {} not found for persona {}",
                msg.conversation_id, msg.persona_id
            )));
        }

        sqlx::query("UPDATE conversations SET updated_at = ?1 WHERE id = ?2;")
            .bind(&now_str)
            .bind(&cid_str)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(())
    }

    /// Updates a message's content, reasoning trace, completion status, and token count transactionally.
    pub async fn update_message_completion(
        &self,
        id: MessageId,
        conversation_id: ConversationId,
        content: &str,
        reasoning_content: Option<&str>,
        status: MessageStatus,
        token_count: Option<u32>,
    ) -> Result<(), StorageError> {
        let now_str = Utc::now().to_rfc3339();
        let cid_str = conversation_id.to_string();
        let mut tx = self.db.pool().begin().await?;
        let res = sqlx::query(
            "UPDATE messages
             SET content = ?1, reasoning_content = ?2, status = ?3, token_count = ?4
             WHERE id = ?5 AND conversation_id = ?6;",
        )
        .bind(content)
        .bind(reasoning_content)
        .bind(status.as_str())
        .bind(token_count.map(i64::from))
        .bind(id.to_string())
        .bind(&cid_str)
        .execute(&mut *tx)
        .await?;
        if res.rows_affected() == 0 {
            return Err(StorageError::InvalidOperation(format!(
                "message {id} not found in conversation {conversation_id}"
            )));
        }

        sqlx::query("UPDATE conversations SET updated_at = ?1 WHERE id = ?2;")
            .bind(&now_str)
            .bind(&cid_str)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(())
    }

    /// Updates a conversation's title.
    pub async fn rename_conversation(
        &self,
        conversation_id: ConversationId,
        title: &str,
    ) -> Result<(), StorageError> {
        let now_str = Utc::now().to_rfc3339();
        sqlx::query("UPDATE conversations SET title = ?1, updated_at = ?2 WHERE id = ?3;")
            .bind(title)
            .bind(now_str)
            .bind(conversation_id.to_string())
            .execute(self.db.pool())
            .await?;
        Ok(())
    }

    /// Updates a conversation's title only if it belongs to `persona_id`.
    pub async fn rename_conversation_for_persona(
        &self,
        persona_id: PersonaId,
        conversation_id: ConversationId,
        title: &str,
    ) -> Result<(), StorageError> {
        let now_str = Utc::now().to_rfc3339();
        let res = sqlx::query(
            "UPDATE conversations SET title = ?1, updated_at = ?2 WHERE id = ?3 AND persona_id = ?4;",
        )
        .bind(title)
        .bind(now_str)
        .bind(conversation_id.to_string())
        .bind(persona_id.to_string())
        .execute(self.db.pool())
        .await?;
        if res.rows_affected() == 0 {
            return Err(StorageError::InvalidOperation(format!(
                "conversation {conversation_id} not found for persona {persona_id}"
            )));
        }
        Ok(())
    }

    /// Deletes a conversation owned by `persona_id` (cascading messages, tools, and verifications).
    pub async fn delete_conversation(
        &self,
        persona_id: PersonaId,
        conversation_id: ConversationId,
    ) -> Result<(), StorageError> {
        let res = sqlx::query("DELETE FROM conversations WHERE id = ?1 AND persona_id = ?2;")
            .bind(conversation_id.to_string())
            .bind(persona_id.to_string())
            .execute(self.db.pool())
            .await?;
        if res.rows_affected() == 0 {
            return Err(StorageError::InvalidOperation(format!(
                "conversation {conversation_id} not found for persona {persona_id}"
            )));
        }
        Ok(())
    }

    /// Marks any leftover `status = 'streaming'` assistant messages as `'cancelled'` on startup.
    pub async fn reconcile_stale_streaming_messages(&self) -> Result<u64, StorageError> {
        let res =
            sqlx::query("UPDATE messages SET status = 'cancelled' WHERE status = 'streaming';")
                .execute(self.db.pool())
                .await?;
        Ok(res.rows_affected())
    }

    /// Lists all messages in a conversation ordered chronologically.
    pub async fn list_messages(
        &self,
        conversation_id: ConversationId,
    ) -> Result<Vec<MessageRecord>, StorageError> {
        let rows = sqlx::query(
            "SELECT id, conversation_id, persona_id, role, content, reasoning_content, status, token_count, created_at
             FROM messages
             WHERE conversation_id = ?1
             ORDER BY created_at ASC, rowid ASC;",
        )
        .bind(conversation_id.to_string())
        .fetch_all(self.db.pool())
        .await?;

        rows.into_iter()
            .map(|r| {
                let id_str: String = r.try_get(0)?;
                let cid_str: String = r.try_get(1)?;
                let pid_str: String = r.try_get(2)?;
                let role_str: String = r.try_get(3)?;
                let content: String = r.try_get(4)?;
                let reasoning_content: Option<String> = r.try_get(5)?;
                let status_str: String = r.try_get(6)?;
                let tok_opt: Option<i64> = r.try_get(7)?;
                let created_str: String = r.try_get(8)?;
                Ok(MessageRecord {
                    id: id_str
                        .parse()
                        .map_err(|e: uuid::Error| StorageError::CorruptData {
                            field: "messages.id",
                            details: e.to_string(),
                        })?,
                    conversation_id: cid_str.parse().map_err(|e: uuid::Error| {
                        StorageError::CorruptData {
                            field: "messages.conversation_id",
                            details: e.to_string(),
                        }
                    })?,
                    persona_id: pid_str.parse().map_err(|e: uuid::Error| {
                        StorageError::CorruptData {
                            field: "messages.persona_id",
                            details: e.to_string(),
                        }
                    })?,
                    role: MessageRole::parse(&role_str).ok_or_else(|| {
                        StorageError::CorruptData {
                            field: "messages.role",
                            details: role_str,
                        }
                    })?,
                    content,
                    reasoning_content,
                    status: MessageStatus::parse(&status_str).ok_or_else(|| {
                        StorageError::CorruptData {
                            field: "messages.status",
                            details: status_str,
                        }
                    })?,
                    token_count: tok_opt.and_then(|v| u32::try_from(v).ok()),
                    created_at: parse_rfc3339("messages.created_at", &created_str)?,
                })
            })
            .collect()
    }
}

fn parse_rfc3339(field: &'static str, raw: &str) -> Result<DateTime<Utc>, StorageError> {
    DateTime::parse_from_rfc3339(raw)
        .map(|dt| dt.with_timezone(&Utc))
        .map_err(|e| StorageError::CorruptData {
            field,
            details: e.to_string(),
        })
}
