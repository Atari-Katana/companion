#![forbid(unsafe_code)]
#![deny(missing_docs)]
//! Headless NDJSON evaluation bridge wrapping Companion's real `AppRuntime` without modifying production code.
//!
//! 1. Responsibility: Reads NDJSON commands from stdin and dispatches onto real Companion crates over an isolated temp DB.
//! 2. Why it exists: Allows the Python evaluation harness to test true SQLite, Engram, CoV, Emotion, and Context behavior.
//! 3. Architectural boundaries: Evaluation adapter binary (`crates/eval_bridge`); logs strictly to stderr.
//! 4. Dependencies: `tokio`, `serde`, `serde_json`, `tracing-subscriber`, `companion`.
//! 5. Relationships: Driven as a subprocess by `evaluation/companion_eval/bridge.py`.

mod handlers_cognitive;
mod handlers_conv;
mod handlers_extra;
mod handlers_mgi;
mod protocol;

use std::io::{self, BufRead, Write};

use serde_json::{Value, json};
use tracing_subscriber::EnvFilter;

use crate::handlers_cognitive::handle_cognitive_op;
use crate::handlers_conv::{BridgeSession, handle_conv_op};
use crate::handlers_mgi::handle_mgi_op;
use crate::protocol::{RpcRequest, RpcResponse, StartParams};

fn write_reply(stdout: &mut io::Stdout, resp: &RpcResponse) {
    if let Ok(line) = serde_json::to_string(resp) {
        let _ = writeln!(stdout, "{line}");
        let _ = stdout.flush();
    }
}

fn dispatch_line(session: &mut Option<BridgeSession>, req: RpcRequest) -> RpcResponse {
    let id = req.id;
    if req.op == "start" {
        if session.is_some() {
            return RpcResponse::failure(id, "session already started");
        }
        let params: StartParams = match serde_json::from_value(req.params) {
            Ok(p) => p,
            Err(e) => return RpcResponse::failure(id, format!("invalid start params: {e}")),
        };
        return match BridgeSession::start(params) {
            Ok(s) => {
                *session = Some(s);
                RpcResponse::success(id, json!({ "started": true }))
            }
            Err(e) => RpcResponse::failure(id, e),
        };
    }

    if req.op == "shutdown" {
        if let Some(s) = session.take() {
            s.shutdown();
        }
        return RpcResponse::success(id, json!({ "stopped": true }));
    }

    let Some(active) = session.as_ref() else {
        return RpcResponse::failure(id, "session not started; call 'start' first");
    };

    match handle_conv_op(active, &req.op, &req.params) {
        Ok(Some(data)) => return RpcResponse::success(id, data),
        Ok(None) => {}
        Err(e) => return RpcResponse::failure(id, e),
    }

    match handle_mgi_op(active, &req.op, &req.params) {
        Ok(Some(data)) => return RpcResponse::success(id, data),
        Ok(None) => {}
        Err(e) => return RpcResponse::failure(id, e),
    }

    match handle_cognitive_op(active, &req.op, &req.params) {
        Ok(Some(data)) => RpcResponse::success(id, data),
        Ok(None) => RpcResponse::failure(id, format!("unknown op '{}'", req.op)),
        Err(e) => RpcResponse::failure(id, e),
    }
}

fn main() {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("warn"));
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(io::stderr)
        .init();

    let stdin = io::stdin();
    let mut stdout = io::stdout();
    let mut session: Option<BridgeSession> = None;

    for line_res in stdin.lock().lines() {
        let Ok(line) = line_res else {
            break;
        };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let req: RpcRequest = match serde_json::from_str(trimmed) {
            Ok(r) => r,
            Err(e) => {
                write_reply(
                    &mut stdout,
                    &RpcResponse::failure(Value::Null, format!("invalid JSON request: {e}")),
                );
                continue;
            }
        };
        let is_shutdown = req.op == "shutdown";
        let resp = dispatch_line(&mut session, req);
        write_reply(&mut stdout, &resp);
        if is_shutdown {
            break;
        }
    }

    if let Some(s) = session.take() {
        s.shutdown();
    }
}
