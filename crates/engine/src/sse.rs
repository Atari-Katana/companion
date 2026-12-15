//! Byte-buffered Server-Sent Events (SSE) stream driver and OpenAI chunk decoder.
//!
//! 1. Responsibility: Frames raw TCP byte chunks into UTF-8 SSE lines, decodes JSON deltas, and enforces EOF/cancel invariants.
//! 2. Why it exists: Prevents multi-byte UTF-8 corruption across TCP splits, premature EOF silent success, and cancel hangs.
//! 3. Architectural boundaries: Internal transport helper used by `DreadnoughtClient::chat_stream`.
//! 4. Dependencies: `futures`, `reqwest`, `serde_json`, `tokio`, `tokio-util`.
//! 5. Relationships: Split out of `crates/engine/src/client.rs` to keep modules modular and <= 500 lines.

use std::time::Duration;

use futures::StreamExt;
use serde_json::Value;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::error::EngineError;
use crate::reasoning_parser::{ParsedSegment, ReasoningStreamParser};
use crate::types::StreamEvent;

enum LineAction {
    Continue,
    Done,
}

pub(crate) async fn drive_sse_stream(
    resp: reqwest::Response,
    idle_secs: u64,
    cancel: CancellationToken,
    tx: mpsc::Sender<Result<StreamEvent, EngineError>>,
) {
    let mut byte_stream = resp.bytes_stream();
    let mut parser = ReasoningStreamParser::new();
    let mut sse_buf: Vec<u8> = Vec::new();
    let mut finish_reason: Option<String> = None;

    loop {
        let next_chunk = tokio::select! {
            biased;
            _ = cancel.cancelled() => {
                drop(byte_stream);
                flush_parser_nonblocking(&mut parser, &tx);
                let _ = tx.try_send(Ok(StreamEvent::Cancelled));
                return;
            }
            _ = tx.closed() => {
                drop(byte_stream);
                return;
            }
            step = tokio::time::timeout(Duration::from_secs(idle_secs), byte_stream.next()) => {
                match step {
                    Ok(chunk) => chunk,
                    Err(_) => {
                        let _ = tx.send(Err(EngineError::StreamIdleTimeout(idle_secs))).await;
                        return;
                    }
                }
            }
        };

        let Some(chunk_res) = next_chunk else {
            break;
        };
        let bytes = match chunk_res {
            Ok(b) => b,
            Err(err) => {
                let _ = tx.send(Err(EngineError::Network(err))).await;
                return;
            }
        };

        sse_buf.extend_from_slice(&bytes);
        while let Some(newline_pos) = sse_buf.iter().position(|&b| b == b'\n') {
            let line_bytes: Vec<u8> = sse_buf.drain(..=newline_pos).collect();
            let trimmed_bytes = &line_bytes[..line_bytes.len() - 1];
            let line = String::from_utf8_lossy(trimmed_bytes)
                .trim_end_matches('\r')
                .to_owned();
            match process_sse_line(&line, &mut parser, &mut finish_reason, &tx).await {
                Ok(LineAction::Continue) => {}
                Ok(LineAction::Done) => return,
                Err(()) => return,
            }
        }
    }

    if !sse_buf.is_empty() {
        let tail = String::from_utf8_lossy(&sse_buf)
            .trim_end_matches('\r')
            .to_owned();
        sse_buf.clear();
        match process_sse_line(&tail, &mut parser, &mut finish_reason, &tx).await {
            Ok(LineAction::Continue) => {}
            Ok(LineAction::Done) => return,
            Err(()) => return,
        }
    }

    if !flush_parser(&mut parser, &tx).await {
        return;
    }
    if finish_reason.is_some() {
        let _ = tx.send(Ok(StreamEvent::Finished { finish_reason })).await;
    } else {
        let _ = tx
            .send(Err(EngineError::Parse(
                "unexpected EOF before [DONE] or finish_reason".to_owned(),
            )))
            .await;
    }
}

async fn process_sse_line(
    line: &str,
    parser: &mut ReasoningStreamParser,
    finish_reason: &mut Option<String>,
    tx: &mpsc::Sender<Result<StreamEvent, EngineError>>,
) -> Result<LineAction, ()> {
    let Some(data) = line.strip_prefix("data:") else {
        return Ok(LineAction::Continue);
    };
    let data = data.trim();
    if data.is_empty() {
        return Ok(LineAction::Continue);
    }
    if data == "[DONE]" {
        if !flush_parser(parser, tx).await {
            return Err(());
        }
        let _ = tx
            .send(Ok(StreamEvent::Finished {
                finish_reason: finish_reason.take(),
            }))
            .await;
        return Ok(LineAction::Done);
    }
    match handle_sse_json(data, parser, finish_reason, tx).await {
        Ok(true) => Ok(LineAction::Continue),
        Ok(false) => Err(()),
        Err(err) => {
            let _ = tx.send(Err(err)).await;
            Err(())
        }
    }
}

async fn handle_sse_json(
    data: &str,
    parser: &mut ReasoningStreamParser,
    finish_reason: &mut Option<String>,
    tx: &mpsc::Sender<Result<StreamEvent, EngineError>>,
) -> Result<bool, EngineError> {
    let val: Value =
        serde_json::from_str(data).map_err(|e| EngineError::Parse(format!("{e}: {data}")))?;
    if let Some(err_val) = val.get("error").filter(|v| !v.is_null()) {
        let msg = err_val
            .get("message")
            .and_then(Value::as_str)
            .or_else(|| err_val.as_str())
            .map(str::to_owned)
            .unwrap_or_else(|| err_val.to_string());
        return Err(EngineError::ServerError {
            status: 500,
            message: msg,
        });
    }

    if let Some(usage) = val.get("usage").filter(|u| !u.is_null()) {
        let prompt_tokens = usage
            .get("prompt_tokens")
            .and_then(Value::as_u64)
            .and_then(|n| u32::try_from(n).ok())
            .unwrap_or(0);
        let completion_tokens = usage
            .get("completion_tokens")
            .and_then(Value::as_u64)
            .and_then(|n| u32::try_from(n).ok())
            .unwrap_or(0);
        if tx
            .send(Ok(StreamEvent::Usage {
                prompt_tokens,
                completion_tokens,
            }))
            .await
            .is_err()
        {
            return Ok(false);
        }
    }

    let Some(choice) = val
        .get("choices")
        .and_then(Value::as_array)
        .and_then(|a| a.first())
    else {
        return Ok(true);
    };

    if let Some(reason) = choice.get("finish_reason").and_then(Value::as_str) {
        *finish_reason = Some(reason.to_owned());
    }

    if let Some(delta) = choice.get("delta") {
        if let Some(rc) = delta
            .get("reasoning_content")
            .or_else(|| delta.get("thinking"))
            .and_then(Value::as_str)
            && let Some(ParsedSegment::Reasoning(text)) = parser.push_reasoning_field(rc)
            && tx
                .send(Ok(StreamEvent::ReasoningDelta(text)))
                .await
                .is_err()
        {
            return Ok(false);
        }
        if let Some(content) = delta.get("content").and_then(Value::as_str) {
            for seg in parser.push_content(content) {
                if !emit_segment(seg, tx).await {
                    return Ok(false);
                }
            }
        }
    }
    Ok(true)
}

async fn flush_parser(
    parser: &mut ReasoningStreamParser,
    tx: &mpsc::Sender<Result<StreamEvent, EngineError>>,
) -> bool {
    for seg in parser.finish() {
        if !emit_segment(seg, tx).await {
            return false;
        }
    }
    true
}

fn flush_parser_nonblocking(
    parser: &mut ReasoningStreamParser,
    tx: &mpsc::Sender<Result<StreamEvent, EngineError>>,
) {
    for seg in parser.finish() {
        let ev = match seg {
            ParsedSegment::Content(s) => StreamEvent::ContentDelta(s),
            ParsedSegment::Reasoning(s) => StreamEvent::ReasoningDelta(s),
        };
        if tx.try_send(Ok(ev)).is_err() {
            break;
        }
    }
}

async fn emit_segment(
    seg: ParsedSegment,
    tx: &mpsc::Sender<Result<StreamEvent, EngineError>>,
) -> bool {
    let ev = match seg {
        ParsedSegment::Content(s) => StreamEvent::ContentDelta(s),
        ParsedSegment::Reasoning(s) => StreamEvent::ReasoningDelta(s),
    };
    tx.send(Ok(ev)).await.is_ok()
}
