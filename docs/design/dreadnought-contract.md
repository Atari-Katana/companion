# Dreadnought HTTP/SSE API Contract

Verified against `/home/davidjackson/dreadnought` (git commit `09bd62b`), specifically:
- `crates/inference-serving/src/server.rs`
- `crates/inference-serving/src/openai_chat.rs`
- `crates/inference-serving/src/openai_responses.rs`
- `crates/inference-serving/src/anthropic_messages.rs`
- `crates/inference-serving/src/prompt_bridge.rs`
- `crates/inference-serving/src/auth_cors.rs`
- `crates/inference-serving/src/error.rs`
- `crates/inference-launcher-core/src/server.rs`

## 1. Base URLs & Path Aliasing

- **`inference-serve`** binds `127.0.0.1:1337` by default.
- **`inference-launcher`** binds `127.0.0.1:1234` by default and proxies `/health`, `/metrics`, `/slots`, `/monitor`, `/v1/*`, and `/v1/v1/*` to the active backend server.
- `dreadnought-chat` defaults to `http://127.0.0.1:1234` (or `http://127.0.0.1:1337` configurable in TOML) and honors the `DREADNOUGHT_URL` environment variable override.
- All `/v1/*` routes are mirrored under `/v1/v1/*` via `canonical_api_path()` (`auth_cors.rs`). Clients should normalize base URLs without a trailing `/v1` or strip duplicate `/v1` segments cleanly.

## 2. Authentication & Headers

- When `--api-key` is configured on Dreadnought, all routes **except** `GET /health` and `GET /metrics` require either:
  - `Authorization: Bearer <token>` (case-insensitive `Bearer` scheme), OR
  - `x-api-key: <token>`.
- Responses include `x-request-id` (OpenAI/general) or `request-id` (Anthropic routes) and `cache-control: no-store`.
- Request body size is capped by `max_request_bytes`; exceeding it returns `413 Payload Too Large` with `error.code = "request_too_large"`.

## 3. Verified Route Table

| Method & Path | Auth | Purpose | Response / Behavior |
|---|---|---|---|
| `GET /health` | No | Liveness check | `200 {"status":"ok"}` or `503 {"status":"unavailable"}` |
| `GET /metrics` (`?format=json`) | No | Runtime metrics | JSON (`?format=json`) or Prometheus `text/plain` |
| `GET /monitor` | If key set | Active slots & stats | JSON telemetry payload |
| `GET /slots` (`?fail_on_no_slot=1`) | If key set | Per-lane slot array | JSON array; `503 no_slot_available` if all busy and `fail_on_no_slot=1` |
| `GET /v1/models` | If key set | Served model metadata | `{"object":"list","data":[{"id", "max_model_len", "architecture", ...}]}` |
| `GET /v1/models/{id}` | If key set | Single model check | `200` model object or `404 not_found` |
| `POST /v1/chat/completions` | If key set | OpenAI Chat Completions | Sync JSON or SSE stream (`text/event-stream`) |
| `POST /v1/responses` | If key set | OpenAI Responses API | Sync JSON or SSE events; `GET` with `Upgrade: websocket` returns `426 websocket_not_supported` |
| `GET/DELETE /v1/responses/{id}` | If key set | Inspect/delete response | JSON stored response or deletion confirmation |
| `POST /v1/responses/{id}/cancel` | If key set | Cancel stored response | Marks stored response `status: "cancelled"` |
| `GET /v1/responses/{id}/input_items` | If key set | Stored input items | JSON array |
| `POST /v1/responses/input_tokens` | If key set | Token count | Input token count JSON |
| `POST /v1/responses/compact` | If key set | Context compaction | GPU `Engine`-backed compaction |
| `POST /v1/messages` | If key set | Anthropic Messages | Sync JSON or Anthropic SSE events |
| `POST /v1/messages/count_tokens` | If key set | Anthropic token count | Token count JSON |
| `POST /v1/decide`, `/v1/systemone` | If key set | Option logprobs | Single-step decision priority evaluation |
| `POST /v1/score` | If key set | Causal NLL/perplexity | Enabled only with `--causal-scoring` |

### Confirmed Missing Capability: Embeddings

- Neither `crates/inference-serving` nor `crates/inference-launcher-core` defines `/v1/embeddings` or any embedding generation route.
- Local artifacts observed: `/home/davidjackson/models/Qwen3.5-9B-nvfp4.inference` (`7.16 GB`) and `/home/davidjackson/dreadnought/models/Qwen3.6-27B-nvfp4.inference` (`16.44 GB`).
- Per Section 2.2 & 3.7 of the directive, `dreadnought-chat` must **not** silently load a local embedding model and awaits explicit user approval on the embedding source (ADR-009).

## 4. Streaming & Tool-Calling Semantics (`POST /v1/chat/completions`)

Verified in `crates/inference-serving/src/openai_chat.rs`:

1. **Request fields supported:** `messages`, `tools`, `max_completion_tokens` / `max_tokens`, `temperature`, `top_p`, `top_k` (`i32`), `min_p`, `presence_penalty`, `frequency_penalty`, `seed`, `stop` (string or array), `ignore_eos`, `response_format` (`text`, `json_object`, `json_schema`, `regex`, `choice`, `grammar`/`gbnf`), `stream` (bool), `tool_loop_guard` (bool, default enabled).
2. **Non-tool SSE (`tools` omitted or empty):**
   - Initial chunk: `delta: {"role": "assistant"}`
   - Token chunks: `delta: {"content": "<decoded_token>"}` emitted one token at a time via `ctx.decode_one_token(ev.token_id)`.
   - Final chunk: `delta: {}`, `finish_reason` (`"stop"`, `"length"`, `"tool_calls"`), plus `usage: {"prompt_tokens", "completion_tokens", "total_tokens"}`.
   - Terminal frame: `data: [DONE]`.
3. **Tool-enabled SSE (`tools` non-empty):**
   - **Important observed behavior:** When `has_tools == true`, `openai_chat.rs` passes `cb = None` to `engine.submit(req, None)` and buffers generation until completion so `parse_tool_calls()` can extract `<tool_call>...</tool_call>`, fenced code blocks, or inline JSON calls before emitting `content` and `tool_calls` SSE deltas (`emit_chat_sse_tool_calls`).
   - Client transport must handle both live token-by-token SSE streams and single-burst tool-call SSE streams gracefully without timing out prematurely during tool generation.
4. **Error frames inside SSE:**
   - Engine or submission failure emits an SSE event whose `data` JSON contains `{"error": {"message": "...", "type": "server_error" | "invalid_request_error"}}` followed by `data: [DONE]`.

## 5. Reasoning / Thinking Token Contract

- Observed in `crates/inference-serving/src/prompt_bridge.rs:122`: Dreadnought passes `"enable_thinking": false` in the Jinja2 template context and emits all decoded tokens via `delta.content` without a `delta.reasoning_content` field.
- However, Qwen3.5 / Qwen3.6 chat templates or future Dreadnought releases may emit `<think>...</think>` blocks in `delta.content` or structured `delta.reasoning_content` / `delta.thinking`.
- **Client Parser Requirement (`crates/engine`):** Implement a streaming incremental tag/field parser that handles:
  1. Structured `delta.reasoning_content` (emits `StreamEvent::ReasoningDelta` directly).
  2. Incremental `<think>` ... `</think>` boundaries split across arbitrary token chunk boundaries (using a small suffix lookahead buffer so partial `<thi` prefixes are never flashed into assistant content).
  3. Clean flush on cancellation or stream end, guaranteeing internal reasoning never leaks into the final assistant response body.

## 6. Cancellation & Error Envelopes

- **Chat Completions cancellation:** Aborting the HTTP response body stream (`reqwest` stream drop + `CancellationToken`) disconnects the SSE consumer and stops token delivery immediately while preserving already-received `content` and `reasoning` buffers in UI/SQLite as a cancelled partial message.
- **Responses API cancellation:** When using `/v1/responses`, `POST /v1/responses/{id}/cancel` is also issued on abort.
- **OpenAI error envelope:** `{"error": {"message": "...", "type": "...", "code": "..."}}` mapped to typed `EngineError` variants (`Unauthorized`, `InvalidRequest`, `NotFound`, `NotSupported`, `Unavailable`, `PayloadTooLarge`, `StreamError`, `Cancelled`).
