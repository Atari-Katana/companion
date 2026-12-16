# Known Limitations & Architectural Boundaries

1. **No Native Companion Headless HTTP/IPC Server:**
   - Companion has no production REST/Unix-socket control plane (`UiBridge` is an in-process Tokio MPSC/watch channel consumed by GPUI).
   - **Resolution:** `crates/eval_bridge` (`companion-eval-bridge`) wraps `AppRuntime::start_with_config_path` and exposes a clean NDJSON stdio protocol without modifying any production crate.
2. **GPUI Rendering Thread Excluded:**
   - Evaluation targets cognitive, persistence, and orchestration behavior independently of X11/Wayland GUI rendering (`gui::run_desktop`), inspecting authoritative `UiEvent` streams and SQLite state instead.
3. **Mocked Inference vs Live Cognition (Mode A vs Mode B):**
   - Mode A (`mock-dreadnought-http`) proves Rust orchestration, SQLite/Engram persistence, CoV draft-isolation guarantees, PAD state-machine mechanics, and context budgeting cleanly without live model nondeterminism.
   - Mode B executes the 29 `live`-tagged scenarios against real `inference-serve` (`Qwen3.5-9B-nvfp4`). Three important Mode B live-run behaviors were observed in `20261216T064344Z_live/evidence/`:
     - **Async Post-Turn Pipeline Latency (`MEM-002`, `INT-001`):** `MEM-002` passed `context_classify` cleanly via live Qwen3.5 (`long_term_semantic`, `confidence=0.95`), but its fixed `wait_ms: 1500` step expired before sequential live `emotion_appraisal` + `engram_extract` HTTP calls could finish (`0` facts stored within 1.5s).
     - **CoVe Revision Trigger vs Accurate Drafts (`COVE-001`, `INT-003`):** Live Qwen3.5 already incorporated `[RECALLED PERSONA MEMORY]` (`1337`) into the Pass 1 draft, so `was_revised` stayed `False` even though the final answer was correct. Mode B also triggers client-cancel `BrokenPipeError` warnings in `_proxy_post` stderr during abort scenarios when the client drops the SSE socket mid-stream.
     - **Direct Answer Style (`CONV-016`, `COVE-013`, `CONV-002`):** `Qwen3.5-9B-nvfp4` answered `2+2` without `<think>` reasoning tokens (`has_reasoning=False`), qualified `"the secret tunnel"` outside fixed literal keywords (`"no single confirmed date..."`), and answered Alice/Rust without echoing `"Copperfield"`.
4. **Live & Stress Subset Coverage:**
   - Only `29` scenarios carry `modes: [..., live]` and `10` carry `modes: [..., stress]`, leaving capabilities below the `50%` assertion threshold marked `INSUFFICIENT EVIDENCE` in Modes B/C by design (`scoring.py`).
5. **Embedding Backend Sensitivity & Line-Count Gate:**
   - `EngramMemoryService::open_production` uses `HybridEmbedder::auto_detect` (`http -> bge -> lexical`); local evaluation falls back to lexical similarity unless `bge-small-en-v1.5` or an HTTP embedder is configured.
   - `scripts/verify.sh` enforces a strict `<= 500` line ceiling across all `.rs`/`.md`/`.toml`/`.sh` files outside `target/` and `.git/`, and `.gitignore` keeps `evaluation/results/` untracked.
