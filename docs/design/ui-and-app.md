# Design Spec: `crates/app` & `crates/ui`

## 1. `crates/app` — Bootstrap, Runtime Wiring & Lifecycle

### Responsibilities
- Binary entry point (`src/main.rs`).
- Initializes `tracing-subscriber` (structured logs + optional JSON log file).
- Loads `AppConfig` from TOML + `DREADNOUGHT_URL` override; ensures `~/library` and `fonts/` directories exist.
- Spawns dedicated multi-threaded Tokio runtime (`tokio::runtime::Builder::new_multi_thread().enable_all()`).
- Opens SQLite pool (`crates/storage`), runs `PRAGMA integrity_check` + migrations, reconciles `attention_beacons`, restores active persona + emotion snapshot + last active conversation.
- Initializes `HeartbeatService`, `ProgressService`, `EngramMemoryService`, `LibraryService`, `CalendarService`, `BeaconEngine`, and `RigAgentService`.
- Starts GPUI via `gpui_platform::application().run(...)`, opens the primary window, logs `window.gpu_specs()` + `cx.platform_info()`, and drives graceful shutdown on window close / SIGINT.

---

## 2. `crates/ui` — GPUI Views, Typography & Interactions

### Layout Topology
- **Top Chrome / Header Bar:** Active persona badge (avatar + name + current mood pill), model/engine health status dot, `Focus Mode` toggle, and **Beacon Rail** (active count badge, highest severity indicator, reduced-motion pulse on new `Actionable+` beacons).
- **Left Navigation Rail:** Switchable workspace panels:
  1. **Chat** (conversation list + streaming thread + composer + CoV toggle + Persona selector)
  2. **Personas** (CRUD, portrait picker, system prompt editor, voice metadata editor, live Emotion & State Inspector)
  3. **Library** (`~/library` status table, New File action cards: `Ingest Now` / `Defer` / `Decline`, re-scan button)
  4. **Calendar & Tasks** (Day / Week / Agenda views, Task list with subtasks/dependencies, Routine editor, Reminder settings)
  5. **Diagnostics & Settings** (Typography 5-role editor + `fonts/` reload warnings, Heartbeat live subscriber table, Beacon Rules & Quiet Hours settings, Salience Inspector)
- **Right Slide-Over Beacon Drawer (`Ctrl+Shift+B`):** Salience-ranked active/snoozed beacon cards (`Inspect / Jump`, `Ask Persona`, `Acknowledge`, `Snooze`, `Resolve`, `Dismiss`).
- **Floating Toast Surface:** Non-blocking top-right toast reserved strictly for `Urgent` / `Critical` beacons when not suppressed by Quiet Hours / Focus Mode.
- **Threshold-Triggered Progress Window:** Secondary GPUI window opened automatically when any `ProgressService` operation exceeds `visibility_threshold_ms` (default 500ms); auto-closes on completion or error (surfacing exact error in main window).

### Chat Stream Rendering
Visually distinct message cards and segments:
- **User Message:** Right/accent-aligned card.
- **Assistant Reasoning / Thinking:** Collapsible muted block (collapsed by default or streaming indicator while inside `<think>`), never merged into final answer body.
- **Assistant Final Answer:** Markdown rendered via `pulldown-cmark` into GPUI styled text runs, lists, headings, blockquotes, and fenced code blocks with monospace font role + one-click **Copy** button.
- **Tool Call / Result Cards:** Inline expandable cards showing tool name, sanitized JSON arguments, live running spinner + elapsed ms, and result or explicit error badge.
- **Chain of Verification Panel:** Collapsible panel attached to verified assistant messages displaying generated verification questions, independent answers, evidence provenance links, discrepancies, and revision status.
- **Generation Controls:** Live token counter / status, **Stop / Cancel** button aborting both UI stream and Dreadnought request.

### Typography & Font Manager (`crates/ui/src/typography/`)
- Five independent roles: `GeneralUi`, `ChatBody`, `Headings`, `Monospace`, `CodeBlocks`.
- Each role specifies `family`, `size_px`, `weight`, `line_height`, and `fallback_chain: Vec<String>`.
- **User `fonts/` Loader:** Scans `~/.config/dreadnought-chat/fonts/` (and workspace `./fonts/` if present) for `.ttf`/`.otf`/`.ttc`.
  - Pre-validates every font file with `ttf_parser::Face::parse(bytes, 0)` in a panic-safe helper **before** calling `cx.text_system().add_fonts(...)`.
  - Corrupted/unreadable font files are skipped cleanly with a persistent non-fatal UI warning banner (never crashes).
  - Supports **Reload Fonts** trigger and checks configured family names against `cx.text_system().all_font_names()`, emitting missing-font warnings and falling back down the role's fallback chain.
