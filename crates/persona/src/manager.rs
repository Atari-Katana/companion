//! Atomic persona switching, emotion snapshot coordination, and CRUD manager.
//!
//! 1. Responsibility: Maintains the active `PersonaRecord` + `PersonaEmotionSession` and switches atomically.
//! 2. Why it exists: Ensures conversation history, emotion state, and Engram scope swap without bleed.
//! 3. Architectural boundaries: Service coordinator using an async switch mutex + sync state lock.
//! 4. Dependencies: `tokio`, `tracing`, `dreadnought-{core,emotion,memory,storage}`.
//! 5. Relationships: Wired into `crates/app` runtime and `heartbeat` emotion tick/flush subscribers.

use std::path::PathBuf;
use std::sync::{Arc, RwLock};

use dreadnought_core::{
    ConversationId, ConversationRecord, DomainEvent, EventBus, MessageRecord, PersonaId,
    PersonaRecord, VoiceMetadata,
};
use dreadnought_emotion::{EmotionDeltaReport, EmotionInspectorState, PersonaEmotionSession};
use dreadnought_memory::EngramMemoryService;
use dreadnought_storage::{ChatRepository, Database, PersonaRepository};
use tokio::sync::Mutex;

use crate::error::PersonaError;

/// Parameters for creating a new persona profile.
#[derive(Debug, Clone)]
pub struct PersonaCreateParams {
    /// Display name.
    pub name: String,
    /// System prompt.
    pub system_prompt: String,
    /// Optional local portrait image path.
    pub portrait_path: Option<PathBuf>,
    /// Voice metadata configuration.
    pub voice_config: VoiceMetadata,
    /// Baseline PAD `[pleasure, arousal, dominance]`.
    pub baseline_pad: [f32; 3],
    /// Decay rate `0.0..=1.0`.
    pub decay_rate: f32,
}

/// Immutable snapshot of the currently active persona session for prompt assembly and UI hydration.
#[derive(Debug, Clone)]
pub struct ActivePersonaSnapshot {
    /// Active persona record.
    pub persona: PersonaRecord,
    /// Active conversation ID.
    pub active_conversation: ConversationId,
    /// Conversations owned by this persona.
    pub conversations: Vec<ConversationRecord>,
    /// Chronological messages of `active_conversation`.
    pub messages: Vec<MessageRecord>,
    /// Natural-language affective prompt prose.
    pub emotion_prose: String,
    /// Detailed emotion inspector state.
    pub emotion_inspector: EmotionInspectorState,
}

struct ActiveSession {
    persona: PersonaRecord,
    emotion: PersonaEmotionSession,
    active_conversation: ConversationId,
    conversations: Vec<ConversationRecord>,
    messages: Vec<MessageRecord>,
}

/// Thread-safe manager owning persona CRUD and atomic switching.
#[derive(Clone)]
pub struct PersonaManager {
    persona_repo: PersonaRepository,
    chat_repo: ChatRepository,
    memory: EngramMemoryService,
    event_bus: EventBus,
    switch_lock: Arc<Mutex<()>>,
    active: Arc<RwLock<ActiveSession>>,
}

impl PersonaManager {
    /// Initializes `PersonaManager`, restoring the last active persona, its emotion snapshot, and conversations.
    pub async fn initialize(
        db: &Database,
        memory: EngramMemoryService,
        event_bus: EventBus,
    ) -> Result<Self, PersonaError> {
        let chat_repo = ChatRepository::new(db.clone());
        let persona_repo = PersonaRepository::new(db.clone());
        let active_id = chat_repo.ensure_default_persona().await?;
        let session = load_session(&persona_repo, &chat_repo, active_id).await?;

        Ok(Self {
            persona_repo,
            chat_repo,
            memory,
            event_bus,
            switch_lock: Arc::new(Mutex::new(())),
            active: Arc::new(RwLock::new(session)),
        })
    }

    /// Returns a consistent snapshot of the currently active persona session.
    #[must_use]
    pub fn active_snapshot(&self) -> ActivePersonaSnapshot {
        let guard = self.active.read().expect("active persona lock poisoned");
        ActivePersonaSnapshot {
            persona: guard.persona.clone(),
            active_conversation: guard.active_conversation,
            conversations: guard.conversations.clone(),
            messages: guard.messages.clone(),
            emotion_prose: guard.emotion.to_prompt_prose(),
            emotion_inspector: guard.emotion.inspector_view(),
        }
    }

    /// Lists all personas in storage.
    pub async fn list_personas(&self) -> Result<Vec<PersonaRecord>, PersonaError> {
        Ok(self.persona_repo.list_personas().await?)
    }

    /// Creates a new persona and an initial `"General"` conversation for it.
    pub async fn create_persona(
        &self,
        params: PersonaCreateParams,
    ) -> Result<PersonaRecord, PersonaError> {
        let rec = self
            .persona_repo
            .create_persona(
                params.name,
                params.system_prompt,
                params.portrait_path,
                params.voice_config,
                params.baseline_pad,
                params.decay_rate,
            )
            .await?;
        let _ = self
            .chat_repo
            .create_conversation(rec.id, "General")
            .await?;
        Ok(rec)
    }

    /// Updates persona fields and refreshes the active in-memory record if it is currently selected.
    pub async fn update_persona(&self, persona: PersonaRecord) -> Result<(), PersonaError> {
        self.persona_repo.update_persona(&persona).await?;
        if let Ok(mut guard) = self.active.write()
            && guard.persona.id == persona.id
        {
            guard.persona = persona;
        }
        Ok(())
    }

    /// Atomically switches to `target_id`, persisting outgoing emotion state with zero bleed.
    pub async fn switch_persona(
        &self,
        target_id: PersonaId,
    ) -> Result<ActivePersonaSnapshot, PersonaError> {
        let _guard = self.switch_lock.lock().await;
        let outgoing = {
            let act = self.active.read().expect("active persona lock");
            if act.persona.id == target_id {
                return Ok(self.active_snapshot());
            }
            (
                act.persona.id,
                act.active_conversation,
                act.emotion.snapshot_json()?,
            )
        };

        // Persist outgoing state before loading target
        let _ = self
            .persona_repo
            .save_emotion_snapshot(outgoing.0, &outgoing.2)
            .await?;
        let _ = self
            .chat_repo
            .set_app_state(&conv_cursor_key(outgoing.0), &format!("\"{}\"", outgoing.1))
            .await?;

        let new_session = load_session(&self.persona_repo, &self.chat_repo, target_id).await?;
        let _ = self
            .chat_repo
            .set_app_state("active_persona_id", &format!("\"{target_id}\""))
            .await?;
        let _ = self
            .chat_repo
            .set_app_state(
                "active_conversation_id",
                &format!("\"{}\"", new_session.active_conversation),
            )
            .await?;

        {
            let mut act = self.active.write().expect("active persona lock");
            *act = new_session;
        }

        self.event_bus.publish(DomainEvent::PersonaSwitched {
            from: outgoing.0,
            to: target_id,
        });

        Ok(self.active_snapshot())
    }

    /// Safeguarded delete: prevents deleting the last persona, switches away if active, and purges Engram scope.
    pub async fn delete_persona(
        &self,
        id: PersonaId,
    ) -> Result<ActivePersonaSnapshot, PersonaError> {
        let personas = self.persona_repo.list_personas().await?;
        if personas.len() <= 1 {
            return Err(PersonaError::Storage(
                dreadnought_storage::StorageError::InvalidOperation(
                    "cannot delete the sole remaining persona".to_owned(),
                ),
            ));
        }

        let current_id = self.active_snapshot().persona.id;
        if current_id == id
            && let Some(fallback) = personas.iter().find(|p| p.id != id)
        {
            self.switch_persona(fallback.id).await?;
        }

        self.persona_repo.delete_persona(id).await?;
        let _ = self.memory.delete_persona_memory(id).await?;
        Ok(self.active_snapshot())
    }

    /// Updates active conversation pointer in the active session (must belong to active persona).
    pub async fn select_conversation(
        &self,
        conversation_id: ConversationId,
    ) -> Result<ActivePersonaSnapshot, PersonaError> {
        let pid = self.active_snapshot().persona.id;
        let convs = self.chat_repo.list_conversations(pid).await?;
        let msgs = self.chat_repo.list_messages(conversation_id).await?;
        let _ = self
            .chat_repo
            .set_app_state("active_conversation_id", &format!("\"{conversation_id}\""))
            .await?;
        let _ = self
            .chat_repo
            .set_app_state(&conv_cursor_key(pid), &format!("\"{conversation_id}\""))
            .await?;

        if let Ok(mut act) = self.active.write()
            && act.persona.id == pid
        {
            act.conversations = convs;
            act.active_conversation = conversation_id;
            act.messages = msgs;
        }
        Ok(self.active_snapshot())
    }

    /// Applies deterministic affect from a user message to the active persona's emotion engine.
    #[must_use]
    pub fn apply_user_affect(&self, text: &str) -> (EmotionDeltaReport, EmotionInspectorState) {
        let (pid, report, view) = {
            let mut act = self.active.write().expect("active persona lock");
            let report = act.emotion.apply_user_message(text);
            let view = act.emotion.inspector_view();
            (act.persona.id, report, view)
        };
        if report.delta_magnitude >= 0.05 {
            self.event_bus.publish(DomainEvent::EmotionUpdated {
                persona_id: pid,
                dominant_emotion: report.dominant_emotion.clone(),
                delta_magnitude: report.delta_magnitude,
            });
        }
        (report, view)
    }

    /// Advances the active persona's emotion engine by one heartbeat tick.
    #[must_use]
    pub fn tick_active_emotion(&self) -> EmotionInspectorState {
        let mut act = self.active.write().expect("active persona lock");
        act.emotion.tick()
    }

    /// Flushes active persona's emotion snapshot to SQLite only if dirty.
    pub async fn flush_active_emotion_if_dirty(&self) -> Result<bool, PersonaError> {
        let maybe_snap = {
            let mut act = self.active.write().expect("active persona lock");
            if !act.emotion.is_dirty() {
                None
            } else {
                let json = act.emotion.snapshot_json()?;
                act.emotion.mark_clean();
                Some((act.persona.id, json))
            }
        };
        let Some((pid, json)) = maybe_snap else {
            return Ok(false);
        };
        Ok(self.persona_repo.save_emotion_snapshot(pid, &json).await?)
    }
}

fn conv_cursor_key(pid: PersonaId) -> String {
    format!("persona_cursor_{pid}")
}

async fn load_session(
    persona_repo: &PersonaRepository,
    chat_repo: &ChatRepository,
    persona_id: PersonaId,
) -> Result<ActiveSession, PersonaError> {
    let persona = persona_repo
        .get_persona(persona_id)
        .await?
        .ok_or(PersonaError::NotFound(persona_id))?;

    let mut emotion =
        PersonaEmotionSession::new(persona.id, persona.baseline_pad, persona.decay_rate);
    if let Some(snap_json) = persona_repo.load_emotion_snapshot(persona.id).await? {
        emotion.restore_from_json(&snap_json)?;
    }

    let mut conversations = chat_repo.list_conversations(persona.id).await?;
    if conversations.is_empty() {
        let created = chat_repo.create_conversation(persona.id, "General").await?;
        conversations.push(created);
    }

    let active_conversation = chat_repo
        .get_app_state(&conv_cursor_key(persona.id))
        .await
        .ok()
        .flatten()
        .and_then(|s| s.trim_matches('"').parse::<ConversationId>().ok())
        .filter(|cid| conversations.iter().any(|c| c.id == *cid))
        .unwrap_or(conversations[0].id);

    let messages = chat_repo.list_messages(active_conversation).await?;

    Ok(ActiveSession {
        persona,
        emotion,
        active_conversation,
        conversations,
        messages,
    })
}
