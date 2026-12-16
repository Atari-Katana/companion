# Workspace Dependencies & Pinning Registry

All pre-1.0 and core dependencies use exact version pinning (`=x.y.z`) in `[workspace.dependencies]` (enforced in Phase 1). Versions below were verified against crates.io (`cargo info`) and local Cargo cache inspection during Phase 0.

## 1. Toolchain

| Tool | Pinned Version | Justification |
|---|---|---|
| Rust toolchain | `1.99.1` | Installed on host; satisfies `rig-core =0.47.2` MSRV (`1.97.1`) and Rust Edition 2024 required by `gpui =0.2.2` and `rig-core =0.47.2` (system default `1.94.1` is below `1.97.1`). |

## 2. Core Framework & Subsystem Crates

| Crate | Exact Pin | License | Edition / MSRV | Features | Purpose & Justification |
|---|---|---|---|---|---|
| `gpui` | `=0.2.2` | Apache-2.0 | 2024 / — | default (`font-kit`, `wayland`, `x11`, `windows-manifest`); dev: `test-support` | GPU-accelerated desktop UI framework (Blade/Vulkan renderer; `gpui 0.3.0` requires unstable `trim_prefix_suffix`). |
| `jamjet-engram` | `=0.5.0` | Apache-2.0 | 2021 / — | default (lib name `engram`) | Embedded temporal knowledge graph, fact store, consolidation, and context builder. |
| `atrium-emotion` | `=0.4.0` | MIT | 2021 / 1.82 | default | Persona-scoped PAD emotion engine with OU drift, circadian rhythm, inertia, compound emotions, and snapshots. |
| `rig-core` | `=0.47.2` | MIT | 2024 / 1.97.1 | `derive` (`default-features = false`) | Core `Tool`, `DynamicTool`, `ToolContext`, `Model`/`DynModel`, `HttpClientExt`, and OpenAI Chat Completions wire (reuses shared `DreadnoughtClient` reqwest pool). |
| `rig-agent` | `=0.47.2` | MIT | 2024 / 1.97.1 | `derive` (`default-features = false`) | Companion crate holding `Agent`, `AgentBuilder`, `AgentRunner`, `AgentHook`, and `ToolServer` in Rig 0.47+. |

## 3. Persistence, Runtime & Transport

| Crate | Pin | License | Features | Justification |
|---|---|---|---|---|
| `sqlx` | `=0.8.6` | MIT / Apache-2.0 | `runtime-tokio`, `sqlite`, `uuid`, `chrono`, `json` | Unified SQLite driver matching `jamjet-engram =0.5.0`'s `sqlx = "0.8"` dependency to avoid `libsqlite3-sys` symbol conflicts. |
| `tokio` | `=1.54.1` | MIT | `rt-multi-thread`, `sync`, `time`, `macros`, `fs`, `signal` | Multi-threaded async runtime isolated from GPUI main thread. |
| `tokio-util` | `=0.7.20` | MIT | default | `CancellationToken` for streaming, progress operations, agents, and heartbeat shutdown. |
| `reqwest` | `=0.12.28` | MIT / Apache-2.0 | `json`, `stream`, `rustls-tls` (`default-features = false`) | Shared HTTP/SSE client matching `jamjet-engram`'s `reqwest 0.12` to prevent duplicate HTTP stacks. |
| `http` | `=1.4.0` | MIT / Apache-2.0 | default | Canonical HTTP request/response types for `rig_core::http_client::HttpClientExt`. |
| `futures` | `=0.3.34` | MIT / Apache-2.0 | default | Async stream combinators for SSE, Rig transport, and GPUI bridges. |
| `async-trait` | `=0.1.92` | MIT / Apache-2.0 | default | Required by `HeartbeatSubscriber`, `engram::EmbeddingProvider`, `VectorStore`, and `LlmClient`. |

## 4. Serialization, Config, Errors & Telemetry

| Crate | Pin | License | Features | Justification |
|---|---|---|---|---|
| `serde` | `=1.0.228` | MIT / Apache-2.0 | `derive`, `rc` | Domain, config, and SQLite JSON serialization. |
| `serde_json` | `=1.0.149` | MIT / Apache-2.0 | `preserve_order`, `raw_value` | SSE parsing, tool arguments, signal metadata (matches `gpui`/`rig-core`). |
| `toml` | `=0.8.23` | MIT / Apache-2.0 | default | Configuration persistence (typography, engine, signals, quiet hours). |
| `thiserror` | `=2.0.21` | MIT / Apache-2.0 | default | Typed library error enums across all crates. |
| `tracing` | `=0.1.44` | MIT | default | Structured spans and diagnostic events. |
| `tracing-subscriber` | `=0.3.23` | MIT | `env-filter`, `fmt`, `json` | Log formatting, filtering, and startup diagnostics. |
| `uuid` | `=1.29.3` | MIT / Apache-2.0 | `v4`, `v7`, `serde` | Time-ordered UUIDv7 (`SignalId`, messages, tools) and UUIDv4 (`PersonaId`, `FactId`). |

## 5. Domain Utilities (Calendar, Library, Markdown, Fonts)

| Crate | Pin | License | Features | Justification |
|---|---|---|---|---|
| `chrono` | `=0.4.46` | MIT / Apache-2.0 | `serde` | Timestamps, durations, and `jamjet-engram` / `atrium-emotion` interop. |
| `chrono-tz` | `=0.10.4` | MIT / Apache-2.0 | default | IANA timezone and DST transition resolution for `crates/calendar`. |
| `rrule` | `=0.14.0` | MIT / Apache-2.0 | default (`by-easter` off) | RFC 5545 recurrence rule parsing and DST-aware occurrence iteration. |
| `sha2` | `=0.10.9` | MIT / Apache-2.0 | default | Stability-gated SHA-256 content hashing for `~/library` files. |
| `hex` | `=0.4.3` | MIT / Apache-2.0 | default | Lowercase hex digest encoding for content hashes. |
| `lopdf` | `=0.47.0` | MIT | `default-features = false` | Pure-Rust `.pdf` text extraction for `crates/library` (avoids C/Poppler FFI and `unsafe`). |
| `pulldown-cmark` | `=0.13.6` | MIT | default | CommonMark/GFM parsing for chat message and code-block rendering. |
| `ttf-parser` | `=0.25.1` | MIT / Apache-2.0 | default | Pre-validation of user font files in `fonts/` before passing to GPUI `add_fonts`. |
| `unicode-segmentation` | `1.12` | MIT / Apache-2.0 | default | Grapheme-cluster word/chunk splitting for library ingestion. |
| `dirs` | `=6.0.0` | MIT / Apache-2.0 | default | Cross-platform home/config/data directory resolution (`~/library`). |
| `schemars` | `=1.0.4` | MIT | `derive` | JSON Schema generation for Rig tools. |

## 6. Dev, Test & Benchmark Dependencies

| Crate | Pin | License | Justification |
|---|---|---|---|
| `axum` | `=0.8.9` | MIT | In-process Dreadnought HTTP/SSE contract test server under `tests/` only. |
| `criterion` | `=0.5.1` | MIT / Apache-2.0 | Rust microbenchmarks for DB, streaming, salience, context, calendar, and scan latencies. |
| `tempfile` | `=3.27.0` | MIT / Apache-2.0 | Isolated temporary directories for SQLite, `fonts/`, and `~/library` tests. |

> All versions match `[workspace.dependencies]` in `Cargo.toml` and `Cargo.lock` (`libc = 0.2.189` preserved for `zed-async-tar` / `gpui =0.2.2`).
