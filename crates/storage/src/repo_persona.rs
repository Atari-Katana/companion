//! Transactional SQLite repository for versioned personas and emotion snapshots.
//!
//! 1. Responsibility: Provides persona CRUD, safeguarded deletion, and emotion snapshot persistence.
//! 2. Why it exists: Keeps persona profiles and affective snapshots transactional and leak-free.
//! 3. Architectural boundaries: Infrastructure repository; maps SQLite rows to `PersonaRecord`.
//! 4. Dependencies: `sqlx`, `serde_json`, `chrono`, `companion-core`, `crate::{Database,StorageError}`.
//! 5. Relationships: Consumed by `crates/persona` and tested in `crates/storage/tests/`.

use std::path::PathBuf;

use chrono::{DateTime, Utc};
use companion_core::{PersonaId, PersonaRecord, VoiceMetadata};
use sqlx::Row;

use crate::error::StorageError;
use crate::pool::Database;

/// Repository managing personas and per-persona emotion snapshots.
#[derive(Debug, Clone)]
pub struct PersonaRepository {
    db: Database,
}

impl PersonaRepository {
    /// Creates a repository backed by `db`.
    #[must_use]
    pub fn new(db: Database) -> Self {
        Self { db }
    }

    /// Lists all persisted personas ordered by creation time.
    pub async fn list_personas(&self) -> Result<Vec<PersonaRecord>, StorageError> {
        let rows = sqlx::query(
            "SELECT id, schema_version, name, system_prompt, portrait_path, voice_config_json,
                    baseline_pad_json, decay_rate, created_at, updated_at
             FROM personas
             ORDER BY created_at ASC, rowid ASC;",
        )
        .fetch_all(self.db.pool())
        .await?;

        rows.into_iter().map(row_to_persona).collect()
    }

    /// Fetches a single persona by ID.
    pub async fn get_persona(&self, id: PersonaId) -> Result<Option<PersonaRecord>, StorageError> {
        let row = sqlx::query(
            "SELECT id, schema_version, name, system_prompt, portrait_path, voice_config_json,
                    baseline_pad_json, decay_rate, created_at, updated_at
             FROM personas
             WHERE id = ?1;",
        )
        .bind(id.to_string())
        .fetch_optional(self.db.pool())
        .await?;

        row.map(row_to_persona).transpose()
    }

    /// Creates and persists a new [`PersonaRecord`].
    pub async fn create_persona(
        &self,
        name: String,
        system_prompt: String,
        portrait_path: Option<PathBuf>,
        voice_config: VoiceMetadata,
        baseline_pad: [f32; 3],
        decay_rate: f32,
    ) -> Result<PersonaRecord, StorageError> {
        let now = Utc::now();
        let rec = PersonaRecord {
            id: PersonaId::new(),
            schema_version: 1,
            name,
            system_prompt,
            portrait_path,
            voice_config,
            baseline_pad,
            decay_rate: decay_rate.clamp(0.0, 1.0),
            created_at: now,
            updated_at: now,
        };
        let voice_json =
            serde_json::to_string(&rec.voice_config).map_err(|e| StorageError::CorruptData {
                field: "personas.voice_config_json",
                details: e.to_string(),
            })?;
        let pad_json =
            serde_json::to_string(&rec.baseline_pad).map_err(|e| StorageError::CorruptData {
                field: "personas.baseline_pad_json",
                details: e.to_string(),
            })?;
        let now_str = now.to_rfc3339();
        let portrait_str = rec
            .portrait_path
            .as_ref()
            .map(|p| p.to_string_lossy().into_owned());

        sqlx::query(
            "INSERT INTO personas
             (id, schema_version, name, system_prompt, portrait_path, voice_config_json,
              baseline_pad_json, decay_rate, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?9);",
        )
        .bind(rec.id.to_string())
        .bind(i64::from(rec.schema_version))
        .bind(&rec.name)
        .bind(&rec.system_prompt)
        .bind(portrait_str)
        .bind(voice_json)
        .bind(pad_json)
        .bind(f64::from(rec.decay_rate))
        .bind(&now_str)
        .execute(self.db.pool())
        .await?;

        Ok(rec)
    }

    /// Updates an existing persona transactionally.
    pub async fn update_persona(&self, persona: &PersonaRecord) -> Result<(), StorageError> {
        let voice_json = serde_json::to_string(&persona.voice_config).map_err(|e| {
            StorageError::CorruptData {
                field: "personas.voice_config_json",
                details: e.to_string(),
            }
        })?;
        let pad_json = serde_json::to_string(&persona.baseline_pad).map_err(|e| {
            StorageError::CorruptData {
                field: "personas.baseline_pad_json",
                details: e.to_string(),
            }
        })?;
        let portrait_str = persona
            .portrait_path
            .as_ref()
            .map(|p| p.to_string_lossy().into_owned());
        let now_str = Utc::now().to_rfc3339();

        let res = sqlx::query(
            "UPDATE personas
             SET name = ?1, system_prompt = ?2, portrait_path = ?3, voice_config_json = ?4,
                 baseline_pad_json = ?5, decay_rate = ?6, updated_at = ?7
             WHERE id = ?8;",
        )
        .bind(&persona.name)
        .bind(&persona.system_prompt)
        .bind(portrait_str)
        .bind(voice_json)
        .bind(pad_json)
        .bind(f64::from(persona.decay_rate.clamp(0.0, 1.0)))
        .bind(now_str)
        .bind(persona.id.to_string())
        .execute(self.db.pool())
        .await?;

        if res.rows_affected() == 0 {
            return Err(StorageError::InvalidOperation(format!(
                "persona {} not found",
                persona.id
            )));
        }
        Ok(())
    }

    /// Deletes `id` inside a transaction, refusing to delete the last remaining persona.
    pub async fn delete_persona(&self, id: PersonaId) -> Result<(), StorageError> {
        let mut tx = self.db.pool().begin().await?;
        let id_str = id.to_string();
        let res = sqlx::query(
            "DELETE FROM personas WHERE id = ?1 AND (SELECT COUNT(*) FROM personas) > 1;",
        )
        .bind(&id_str)
        .execute(&mut *tx)
        .await?;

        if res.rows_affected() == 0 {
            let exists: Option<String> =
                sqlx::query_scalar("SELECT id FROM personas WHERE id = ?1;")
                    .bind(&id_str)
                    .fetch_optional(&mut *tx)
                    .await?;
            if exists.is_some() {
                return Err(StorageError::InvalidOperation(
                    "cannot delete the sole remaining persona".to_owned(),
                ));
            }
            return Err(StorageError::InvalidOperation(format!(
                "persona {id} not found"
            )));
        }

        sqlx::query("DELETE FROM app_state WHERE key = ?1;")
            .bind(format!("persona_cursor_{id}"))
            .execute(&mut *tx)
            .await?;
        sqlx::query("DELETE FROM signals WHERE scope_key = ?1;")
            .bind(format!("persona:{id}"))
            .execute(&mut *tx)
            .await?;
        crate::repo_mgi::MemoryIntegrityRepository::delete_scope_in_tx(
            &mut tx,
            &format!("companion:{id}"),
        )
        .await?;
        tx.commit().await?;
        Ok(())
    }

    /// Loads serialized `atrium_emotion::EmotionSnapshot` JSON for `persona_id`.
    pub async fn load_emotion_snapshot(
        &self,
        persona_id: PersonaId,
    ) -> Result<Option<String>, StorageError> {
        let raw = sqlx::query_scalar::<_, String>(
            "SELECT snapshot_json FROM emotion_snapshots WHERE persona_id = ?1;",
        )
        .bind(persona_id.to_string())
        .fetch_optional(self.db.pool())
        .await?;
        Ok(raw)
    }

    /// Persists serialized `EmotionSnapshot` JSON only when changed (returns `true` if written).
    pub async fn save_emotion_snapshot(
        &self,
        persona_id: PersonaId,
        snapshot_json: &str,
    ) -> Result<bool, StorageError> {
        if let Some(existing) = self.load_emotion_snapshot(persona_id).await?
            && existing == snapshot_json
        {
            return Ok(false);
        }
        let now_str = Utc::now().to_rfc3339();
        sqlx::query(
            "INSERT INTO emotion_snapshots (persona_id, snapshot_json, updated_at)
             VALUES (?1, ?2, ?3)
             ON CONFLICT(persona_id) DO UPDATE
             SET snapshot_json = excluded.snapshot_json, updated_at = excluded.updated_at;",
        )
        .bind(persona_id.to_string())
        .bind(snapshot_json)
        .bind(now_str)
        .execute(self.db.pool())
        .await?;
        Ok(true)
    }
}

fn row_to_persona(r: sqlx::sqlite::SqliteRow) -> Result<PersonaRecord, StorageError> {
    let id_str: String = r.try_get("id")?;
    let schema_i64: i64 = r.try_get("schema_version")?;
    let portrait_opt: Option<String> = r.try_get("portrait_path")?;
    let voice_raw: String = r.try_get("voice_config_json")?;
    let pad_raw: String = r.try_get("baseline_pad_json")?;
    let decay_f64: f64 = r.try_get("decay_rate")?;
    let created_str: String = r.try_get("created_at")?;
    let updated_str: String = r.try_get("updated_at")?;

    let voice_config: VoiceMetadata = serde_json::from_str(&voice_raw).unwrap_or_default();
    let baseline_pad: [f32; 3] = serde_json::from_str(&pad_raw).unwrap_or([0.0, 0.0, 0.0]);

    Ok(PersonaRecord {
        id: id_str
            .parse()
            .map_err(|e: uuid::Error| StorageError::CorruptData {
                field: "personas.id",
                details: e.to_string(),
            })?,
        schema_version: u32::try_from(schema_i64).unwrap_or(1),
        name: r.try_get("name")?,
        system_prompt: r.try_get("system_prompt")?,
        portrait_path: portrait_opt.map(PathBuf::from),
        voice_config,
        baseline_pad,
        decay_rate: decay_f64 as f32,
        created_at: parse_dt("personas.created_at", &created_str)?,
        updated_at: parse_dt("personas.updated_at", &updated_str)?,
    })
}

fn parse_dt(field: &'static str, raw: &str) -> Result<DateTime<Utc>, StorageError> {
    DateTime::parse_from_rfc3339(raw)
        .map(|dt| dt.with_timezone(&Utc))
        .map_err(|e| StorageError::CorruptData {
            field,
            details: e.to_string(),
        })
}
