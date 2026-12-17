//! Byte-buffered Server-Sent Events (SSE) stream driver and OpenAI chunk decoder.
//!
//! 1. Responsibility: Frames raw TCP byte chunks into UTF-8 SSE lines, decodes JSON deltas, and enforces EOF/cancel invariants.
//! 2. Why it exists: Prevents multi-byte UTF-8 corruption across TCP splits, premature EOF silent success, and cancel hangs.
//! 3. Architectural boundaries: Internal transport helper used by `DreadnoughtClient::chat_stream`.
//! 4. Dependencies: `futures`, `reqwest`, `serde_json`, `tokio`, `tokio-util`.
//! 5. Relationships: Split out of `crates/engine/src/client.rs` to keep modules modular and <= 500 lines.

use std::borrow::Cow;
use std::time::Duration;

use futures::StreamExt;
use serde::Deserialize;
use serde_json::Value;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::error::EngineError;
use crate::reasoning_parser::{ParsedSegment, ReasoningStreamParser};
use crate::types::StreamEvent;

const MAX_SSE_LINE_BYTES: usize = 4 * 1024 * 1024;
const SSE_COMPACT_THRESHOLD: usize = 4096;
const CANCEL_TERMINAL_SEND_TIMEOUT: Duration = Duration::from_millis(250);

#[derive(Deserialize)]
struct SseChunk<'a> {
    #[serde(default)]
    error: Option<Value>,
    #[serde(default)]
    usage: Option<SseUsage>,
    #[serde(borrow, default, deserialize_with = "deserialize_first_choice")]
    choices: Option<SseChoice<'a>>,
}

#[derive(Deserialize)]
struct SseUsage {
    #[serde(default)]
    prompt_tokens: Option<u64>,
    #[serde(default)]
    completion_tokens: Option<u64>,
}

#[derive(Deserialize)]
struct SseChoice<'a> {
    #[serde(borrow, default)]
    finish_reason: Option<Cow<'a, str>>,
    #[serde(borrow, default)]
    delta: Option<SseDelta<'a>>,
}

#[derive(Deserialize)]
struct SseDelta<'a> {
    #[serde(borrow, default)]
    content: Option<Cow<'a, str>>,
    #[serde(borrow, default)]
    reasoning_content: Option<Cow<'a, str>>,
    #[serde(borrow, default)]
    thinking: Option<Cow<'a, str>>,
}

fn deserialize_first_choice<'de, D>(deserializer: D) -> Result<Option<SseChoice<'de>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    struct FirstChoiceVisitor;

    impl<'de> serde::de::Visitor<'de> for FirstChoiceVisitor {
        type Value = Option<SseChoice<'de>>;

        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("null or an array of SSE choices")
        }

        fn visit_unit<E: serde::de::Error>(self) -> Result<Self::Value, E> {
            Ok(None)
        }

        fn visit_none<E: serde::de::Error>(self) -> Result<Self::Value, E> {
            Ok(None)
        }

        fn visit_seq<A: serde::de::SeqAccess<'de>>(
            self,
            mut seq: A,
        ) -> Result<Self::Value, A::Error> {
            let first = seq.next_element::<SseChoice<'de>>()?;
            while seq.next_element::<serde::de::IgnoredAny>()?.is_some() {}
            Ok(first)
        }
    }

    deserializer.deserialize_any(FirstChoiceVisitor)
}

fn decode_sse_line(mut bytes: &[u8]) -> Cow<'_, str> {
    while let Some((&b'\r', rest)) = bytes.split_last() {
        bytes = rest;
    }
    match std::str::from_utf8(bytes) {
        Ok(valid) => Cow::Borrowed(valid),
        Err(_) => String::from_utf8_lossy(bytes),
    }
}

enum LineAction {
    Continue,
    Done,
    Cancelled,
    Closed,
}

enum SendStatus {
    Sent,
    Cancelled,
    Closed,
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
    let mut pos: usize = 0;
    let mut finish_reason: Option<String> = None;

    loop {
        let next_chunk = tokio::select! {
            biased;
            _ = cancel.cancelled() => {
                drop(byte_stream);
                finish_cancelled(&mut parser, &tx).await;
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
                        let _ = send_cancellable(
                            &tx,
                            Err(EngineError::StreamIdleTimeout(idle_secs)),
                            &cancel,
                        )
                        .await;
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
                let _ = send_cancellable(&tx, Err(EngineError::Network(err)), &cancel).await;
                return;
            }
        };

        sse_buf.extend_from_slice(&bytes);
        while let Some(rel_nl) = sse_buf[pos..].iter().position(|&b| b == b'\n') {
            if rel_nl > MAX_SSE_LINE_BYTES {
                let _ = send_cancellable(
                    &tx,
                    Err(EngineError::Parse(
                        "SSE line exceeded maximum 4 MiB buffer size".to_owned(),
                    )),
                    &cancel,
                )
                .await;
                return;
            }
            if cancel.is_cancelled() {
                drop(byte_stream);
                finish_cancelled(&mut parser, &tx).await;
                return;
            }
            let line_end = pos + rel_nl;
            let trimmed_bytes = &sse_buf[pos..line_end];
            pos = line_end + 1;
            let line = decode_sse_line(trimmed_bytes);
            match process_sse_line(line.as_ref(), &mut parser, &mut finish_reason, &cancel, &tx)
                .await
            {
                LineAction::Continue => {}
                LineAction::Done | LineAction::Closed => return,
                LineAction::Cancelled => {
                    drop(byte_stream);
                    finish_cancelled(&mut parser, &tx).await;
                    return;
                }
            }
        }
        if pos >= sse_buf.len() {
            sse_buf.clear();
            pos = 0;
        } else if pos >= SSE_COMPACT_THRESHOLD {
            sse_buf.drain(..pos);
            pos = 0;
        }
        if sse_buf.len() - pos > MAX_SSE_LINE_BYTES {
            let _ = send_cancellable(
                &tx,
                Err(EngineError::Parse(
                    "SSE line exceeded maximum 4 MiB buffer size".to_owned(),
                )),
                &cancel,
            )
            .await;
            return;
        }
    }

    if cancel.is_cancelled() {
        finish_cancelled(&mut parser, &tx).await;
        return;
    }

    if pos < sse_buf.len() {
        let tail = decode_sse_line(&sse_buf[pos..]);
        let action =
            process_sse_line(tail.as_ref(), &mut parser, &mut finish_reason, &cancel, &tx).await;
        sse_buf.clear();
        match action {
            LineAction::Continue => {}
            LineAction::Done | LineAction::Closed => return,
            LineAction::Cancelled => {
                finish_cancelled(&mut parser, &tx).await;
                return;
            }
        }
    }

    match flush_parser(&mut parser, &cancel, &tx).await {
        SendStatus::Sent => {}
        SendStatus::Cancelled => {
            finish_cancelled(&mut parser, &tx).await;
            return;
        }
        SendStatus::Closed => return,
    }
    if finish_reason.is_some() {
        let _ = send_cancellable(&tx, Ok(StreamEvent::Finished { finish_reason }), &cancel).await;
    } else {
        let _ = send_cancellable(
            &tx,
            Err(EngineError::Parse(
                "unexpected EOF before [DONE] or finish_reason".to_owned(),
            )),
            &cancel,
        )
        .await;
    }
}

async fn process_sse_line(
    line: &str,
    parser: &mut ReasoningStreamParser,
    finish_reason: &mut Option<String>,
    cancel: &CancellationToken,
    tx: &mpsc::Sender<Result<StreamEvent, EngineError>>,
) -> LineAction {
    let Some(data) = line.strip_prefix("data:") else {
        return LineAction::Continue;
    };
    let data = data.trim();
    if data.is_empty() {
        return LineAction::Continue;
    }
    if data == "[DONE]" {
        match flush_parser(parser, cancel, tx).await {
            SendStatus::Sent => {}
            SendStatus::Cancelled => return LineAction::Cancelled,
            SendStatus::Closed => return LineAction::Closed,
        }
        return match send_cancellable(
            tx,
            Ok(StreamEvent::Finished {
                finish_reason: finish_reason.take(),
            }),
            cancel,
        )
        .await
        {
            SendStatus::Sent | SendStatus::Closed => LineAction::Done,
            SendStatus::Cancelled => LineAction::Cancelled,
        };
    }
    match handle_sse_json(data, parser, finish_reason, cancel, tx).await {
        Ok(LineAction::Continue) => LineAction::Continue,
        Ok(other) => other,
        Err(err) => {
            let _ = send_cancellable(tx, Err(err), cancel).await;
            LineAction::Done
        }
    }
}

async fn handle_sse_json(
    data: &str,
    parser: &mut ReasoningStreamParser,
    finish_reason: &mut Option<String>,
    cancel: &CancellationToken,
    tx: &mpsc::Sender<Result<StreamEvent, EngineError>>,
) -> Result<LineAction, EngineError> {
    let chunk: SseChunk<'_> =
        serde_json::from_str(data).map_err(|e| EngineError::Parse(format!("{e}: {data}")))?;
    if let Some(err_val) = chunk.error.as_ref().filter(|v| !v.is_null()) {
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

    if let Some(usage) = chunk.usage {
        let prompt_tokens = usage
            .prompt_tokens
            .and_then(|n| u32::try_from(n).ok())
            .unwrap_or(0);
        let completion_tokens = usage
            .completion_tokens
            .and_then(|n| u32::try_from(n).ok())
            .unwrap_or(0);
        match send_cancellable(
            tx,
            Ok(StreamEvent::Usage {
                prompt_tokens,
                completion_tokens,
            }),
            cancel,
        )
        .await
        {
            SendStatus::Sent => {}
            SendStatus::Cancelled => return Ok(LineAction::Cancelled),
            SendStatus::Closed => return Ok(LineAction::Closed),
        }
    }

    let Some(choice) = chunk.choices else {
        return Ok(LineAction::Continue);
    };

    if let Some(reason) = choice.finish_reason {
        *finish_reason = Some(reason.into_owned());
    }

    if let Some(delta) = choice.delta {
        if let Some(rc) = delta
            .reasoning_content
            .as_deref()
            .or(delta.thinking.as_deref())
            && let Some(ParsedSegment::Reasoning(text)) = parser.push_reasoning_field(rc)
        {
            match send_cancellable(tx, Ok(StreamEvent::ReasoningDelta(text)), cancel).await {
                SendStatus::Sent => {}
                SendStatus::Cancelled => return Ok(LineAction::Cancelled),
                SendStatus::Closed => return Ok(LineAction::Closed),
            }
        }
        if let Some(content) = delta.content.as_deref() {
            for seg in parser.push_content(content) {
                match emit_segment(seg, cancel, tx).await {
                    SendStatus::Sent => {}
                    SendStatus::Cancelled => return Ok(LineAction::Cancelled),
                    SendStatus::Closed => return Ok(LineAction::Closed),
                }
            }
        }
    }
    Ok(LineAction::Continue)
}

async fn finish_cancelled(
    parser: &mut ReasoningStreamParser,
    tx: &mpsc::Sender<Result<StreamEvent, EngineError>>,
) {
    flush_parser_nonblocking(parser, tx);
    tokio::select! {
        biased;
        _ = tx.closed() => {}
        _ = tokio::time::timeout(CANCEL_TERMINAL_SEND_TIMEOUT, tx.send(Ok(StreamEvent::Cancelled))) => {}
    }
}

async fn send_cancellable(
    tx: &mpsc::Sender<Result<StreamEvent, EngineError>>,
    item: Result<StreamEvent, EngineError>,
    cancel: &CancellationToken,
) -> SendStatus {
    tokio::select! {
        biased;
        _ = cancel.cancelled() => SendStatus::Cancelled,
        res = tx.send(item) => {
            if res.is_ok() { SendStatus::Sent } else { SendStatus::Closed }
        }
    }
}

async fn flush_parser(
    parser: &mut ReasoningStreamParser,
    cancel: &CancellationToken,
    tx: &mpsc::Sender<Result<StreamEvent, EngineError>>,
) -> SendStatus {
    for seg in parser.finish() {
        match emit_segment(seg, cancel, tx).await {
            SendStatus::Sent => {}
            other => return other,
        }
    }
    SendStatus::Sent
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
    cancel: &CancellationToken,
    tx: &mpsc::Sender<Result<StreamEvent, EngineError>>,
) -> SendStatus {
    let ev = match seg {
        ParsedSegment::Content(s) => StreamEvent::ContentDelta(s),
        ParsedSegment::Reasoning(s) => StreamEvent::ReasoningDelta(s),
    };
    send_cancellable(tx, Ok(ev), cancel).await
}
