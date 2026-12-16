//! Runtime lifecycle, UI command execution, conversation queries, and event buffer handlers.
//!
//! 1. Responsibility: Owns the active isolated `AppRuntime` and exposes conversation/turn RPC methods.
//! 2. Why it exists: Enables deterministic multi-turn, streaming, cancel, and restart evaluation from Python.
//! 3. Architectural boundaries: Bridge RPC adapter calling public `companion` APIs only.
//! 4. Dependencies: `companion`, `companion-{core,ui}`, `tokio`, `serde_json`.
//! 5. Relationships: Dispatched from `main.rs`; paired with `handlers_cognitive.rs`.

use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use companion::AppRuntime;
use companion_core::ConversationId;
use companion_ui::UiCommand;
use serde_json::{Value, json};
use tokio::sync::mpsc;

use crate::protocol::{StartParams, build_isolated_config, parse_id_field, serialize_ui_event};

/// Live bridge session holding an isolated [`AppRuntime`] and background event drain thread.
pub(crate) struct BridgeSession {
    pub runtime: AppRuntime,
    pub cmd_tx: mpsc::Sender<UiCommand>,
    pub events: Arc<Mutex<Vec<Value>>>,
    drain_thread: Option<JoinHandle<()>>,
}

impl BridgeSession {
    pub(crate) fn start(params: StartParams) -> Result<Self, String> {
        let cfg = build_isolated_config(&params)?;
        let (runtime, mut bridge) = AppRuntime::start_with_config_path(cfg, None)?;
        let cmd_tx = bridge.cmd_tx.clone();
        let events = Arc::new(Mutex::new(Vec::new()));
        let events_buf = Arc::clone(&events);
        let mut rx = bridge
            .event_rx
            .take()
            .ok_or_else(|| "UiBridge missing event_rx".to_owned())?;

        let drain_thread = std::thread::Builder::new()
            .name("eval-bridge-ui-drain".to_owned())
            .spawn(move || {
                let mut seq = 1_u64;
                while let Some(ev) = rx.blocking_recv() {
                    let item = serialize_ui_event(seq, ev);
                    seq = seq.saturating_add(1);
                    if let Ok(mut guard) = events_buf.lock() {
                        guard.push(item);
                    }
                }
            })
            .map_err(|e| format!("failed to spawn UI event drain thread: {e}"))?;

        Ok(Self {
            runtime,
            cmd_tx,
            events,
            drain_thread: Some(drain_thread),
        })
    }

    pub(crate) fn shutdown(mut self) {
        self.runtime.shutdown();
        if let Some(handle) = self.drain_thread.take() {
            let _ = handle.join();
        }
    }

    pub(crate) fn send_cmd(&self, cmd: UiCommand) -> Result<(), String> {
        self.cmd_tx
            .blocking_send(cmd)
            .map_err(|e| format!("failed to send UiCommand: {e}"))
    }

    pub(crate) fn event_len(&self) -> usize {
        self.events.lock().map_or(0, |g| g.len())
    }

    pub(crate) fn events_since(&self, start_idx: usize) -> Vec<Value> {
        self.events.lock().map_or_else(
            |_| Vec::new(),
            |g| g.get(start_idx..).unwrap_or(&[]).to_vec(),
        )
    }

    pub(crate) fn drain_events(&self) -> Vec<Value> {
        self.events
            .lock()
            .map_or_else(|_| Vec::new(), |mut g| std::mem::take(&mut *g))
    }
}

pub(crate) fn handle_conv_op(
    session: &BridgeSession,
    op: &str,
    params: &Value,
) -> Result<Option<Value>, String> {
    let val = match op {
        "drain_events" => json!({ "events": session.drain_events() }),
        "runtime_info" => {
            let snap = session.runtime.persona_manager().active_snapshot();
            json!({
                "database_path": session.runtime.config().storage.database_path,
                "base_url": session.runtime.config().engine.base_url,
                "model_id": session.runtime.config().engine.model_id,
                "active_persona_id": snap.persona.id,
                "active_conversation_id": snap.active_conversation,
                "embedder_backend": session.runtime.memory().embedder_backend(),
            })
        }
        "wait_ms" => {
            let ms = params.get("ms").and_then(Value::as_u64).unwrap_or(100);
            std::thread::sleep(Duration::from_millis(ms.min(30_000)));
            json!({ "waited_ms": ms.min(30_000) })
        }
        "send_message" => handle_send_message(session, params)?,
        "cancel_generation" => {
            let cid = resolve_conv_id(session, params)?;
            session.send_cmd(UiCommand::CancelGeneration {
                conversation_id: cid,
            })?;
            json!({ "conversation_id": cid })
        }
        "new_conversation" => {
            let title = params.get("title").and_then(Value::as_str);
            let snap = session.runtime.persona_manager().active_snapshot();
            let conv = session
                .runtime
                .block_on(
                    session
                        .runtime
                        .repo()
                        .create_conversation(snap.persona.id, title.unwrap_or("New Chat")),
                )
                .map_err(|e| format!("create_conversation failed: {e}"))?;
            let updated = session
                .runtime
                .block_on(
                    session
                        .runtime
                        .persona_manager()
                        .select_conversation(conv.id),
                )
                .map_err(|e| format!("select_conversation failed: {e}"))?;
            json!({
                "conversation": conv,
                "active_conversation": updated.active_conversation,
            })
        }
        "select_conversation" => {
            let cid: ConversationId = parse_id_field(params, "conversation_id")?;
            let snap = session
                .runtime
                .block_on(session.runtime.persona_manager().select_conversation(cid))
                .map_err(|e| format!("select_conversation failed: {e}"))?;
            json!({
                "active_conversation": snap.active_conversation,
                "messages": snap.messages,
            })
        }
        "rename_conversation" => {
            let cid: ConversationId = parse_id_field(params, "conversation_id")?;
            let title = params
                .get("title")
                .and_then(Value::as_str)
                .ok_or_else(|| "missing string parameter 'title'".to_owned())?;
            let snap = session
                .runtime
                .block_on(
                    session
                        .runtime
                        .persona_manager()
                        .rename_conversation(cid, title),
                )
                .map_err(|e| format!("rename_conversation failed: {e}"))?;
            json!({ "conversations": snap.conversations })
        }
        "delete_conversation" => {
            let cid: ConversationId = parse_id_field(params, "conversation_id")?;
            session.send_cmd(UiCommand::DeleteConversation {
                conversation_id: cid,
            })?;
            std::thread::sleep(Duration::from_millis(50));
            json!({ "deleted": cid })
        }
        "list_conversations" => {
            let pid = match params.get("persona_id").and_then(Value::as_str) {
                Some(_) => parse_id_field(params, "persona_id")?,
                None => {
                    session
                        .runtime
                        .persona_manager()
                        .active_snapshot()
                        .persona
                        .id
                }
            };
            let convs = session
                .runtime
                .block_on(session.runtime.repo().list_conversations(pid))
                .map_err(|e| format!("list_conversations failed: {e}"))?;
            json!({ "conversations": convs })
        }
        "list_messages" => {
            let cid = resolve_conv_id(session, params)?;
            let msgs = session
                .runtime
                .block_on(session.runtime.repo().list_messages(cid))
                .map_err(|e| format!("list_messages failed: {e}"))?;
            json!({ "conversation_id": cid, "messages": msgs })
        }
        "set_verify_enabled" => {
            let enabled = params
                .get("enabled")
                .and_then(Value::as_bool)
                .ok_or_else(|| "missing bool parameter 'enabled'".to_owned())?;
            let cursor = session.event_len();
            session.send_cmd(UiCommand::SetVerificationEnabled(enabled))?;
            wait_for_setting_ack(session, cursor, "VerificationSettingChanged", 2_000)?;
            json!({ "verify_enabled": enabled })
        }
        "set_tools_enabled" => {
            let enabled = params
                .get("enabled")
                .and_then(Value::as_bool)
                .ok_or_else(|| "missing bool parameter 'enabled'".to_owned())?;
            let cursor = session.event_len();
            session.send_cmd(UiCommand::SetToolsEnabled(enabled))?;
            wait_for_setting_ack(session, cursor, "ToolsSettingChanged", 2_000)?;
            json!({ "tools_enabled": enabled })
        }
        _ => return Ok(None),
    };
    Ok(Some(val))
}

fn resolve_conv_id(session: &BridgeSession, params: &Value) -> Result<ConversationId, String> {
    if params.get("conversation_id").is_some() {
        parse_id_field(params, "conversation_id")
    } else {
        Ok(session
            .runtime
            .persona_manager()
            .active_snapshot()
            .active_conversation)
    }
}

fn wait_for_setting_ack(
    session: &BridgeSession,
    cursor: usize,
    kind: &str,
    timeout_ms: u64,
) -> Result<(), String> {
    let deadline = Instant::now() + Duration::from_millis(timeout_ms);
    while Instant::now() < deadline {
        if session
            .events_since(cursor)
            .iter()
            .any(|item| item["event"]["kind"].as_str() == Some(kind))
        {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    Err(format!("timed out waiting for '{kind}' acknowledgement"))
}

fn handle_send_message(session: &BridgeSession, params: &Value) -> Result<Value, String> {
    let cid = resolve_conv_id(session, params)?;
    let text = params
        .get("text")
        .and_then(Value::as_str)
        .ok_or_else(|| "missing string parameter 'text'".to_owned())?
        .to_owned();
    let wait_terminal = params
        .get("wait_terminal")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let timeout_ms = params
        .get("timeout_ms")
        .and_then(Value::as_u64)
        .unwrap_or(30_000);

    let cursor = session.event_len();
    let expected_user_text = text.clone();
    session.send_cmd(UiCommand::SendMessage {
        conversation_id: cid,
        text,
    })?;
    if !wait_terminal {
        return Ok(json!({ "conversation_id": cid, "cursor": cursor, "queued": true }));
    }

    let cid_str = cid.to_string();
    let deadline = Instant::now() + Duration::from_millis(timeout_ms);
    let mut terminal_event: Option<Value> = None;
    while Instant::now() < deadline {
        let evs = session.events_since(cursor);
        let mut saw_user_added = false;
        let mut target_turn_id: Option<String> = None;
        for item in &evs {
            let ev = &item["event"];
            let kind = ev["kind"].as_str().unwrap_or("");
            let ev_cid = ev["conversation_id"].as_str().unwrap_or("");
            if ev_cid != cid_str {
                continue;
            }
            if kind == "MessageAdded"
                && ev["message"]["role"].as_str() == Some("user")
                && ev["message"]["content"].as_str() == Some(expected_user_text.as_str())
            {
                saw_user_added = true;
                continue;
            }
            if !saw_user_added {
                continue;
            }
            if kind == "TurnStarted" {
                target_turn_id = ev["turn_id"].as_str().map(str::to_owned);
                continue;
            }
            if matches!(kind, "StreamFinished" | "StreamCancelled" | "StreamError") {
                let ev_tid = ev["turn_id"].as_str();
                if let Some(ref tid) = target_turn_id {
                    if ev_tid == Some(tid.as_str()) {
                        terminal_event = Some(ev.clone());
                        break;
                    }
                } else if kind == "StreamError" {
                    terminal_event = Some(ev.clone());
                    break;
                }
            }
        }
        if terminal_event.is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let Some(term) = terminal_event else {
        return Err(format!(
            "timed out after {timeout_ms}ms waiting for terminal event in conversation {cid}"
        ));
    };
    let turn_events = session.events_since(cursor);
    let messages = session
        .runtime
        .block_on(session.runtime.repo().list_messages(cid))
        .map_err(|e| format!("list_messages failed: {e}"))?;
    Ok(json!({
        "conversation_id": cid,
        "terminal_event": term,
        "events": turn_events,
        "messages": messages,
    }))
}
