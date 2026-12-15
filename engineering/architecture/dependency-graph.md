# Crate Dependency Graph & Layering Invariants

## Strict Unidirectional DAG
1. **Layer 0 (Domain Core):** `companion-core`, `companion-emotion` (`atrium-emotion`). Zero dependencies on `gpui`, `sqlx`, `reqwest`, or `tokio` runtime services.
2. **Layer 1 (Infrastructure):** `companion-storage` (`sqlx`) -> `companion-core`. Never depends on service crates or `ui`.
3. **Layer 2 (Domain & Engine Services):**
   - `companion-engine` (`reqwest`) -> `companion-core`
   - `companion-progress`, `companion-heartbeat` -> `companion-core`
   - `companion-memory` (`jamjet-engram`) -> `companion-storage`, `companion-engine`, `companion-core`
   - `companion-persona` -> `companion-storage`, `companion-memory`, `companion-emotion`, `companion-core`
   - `companion-library` (`lopdf`) -> `companion-storage`, `companion-memory`, `companion-progress`, `companion-core`
   - `companion-calendar` (`rrule`, `chrono-tz`) -> `companion-storage`, `companion-core`
   - `companion-beacons` -> `companion-storage`, `companion-core`
   - `companion-context` -> `companion-engine`, `companion-memory`, `companion-core`
   - `companion-verify` -> `companion-engine`, `companion-library`, `companion-memory`, `companion-core`
   - `companion-agents` (`rig-core`, `rig-agent`) -> `companion-engine`, `companion-memory`, `companion-library`, `companion-calendar`, `companion-beacons`, `companion-storage`, `companion-core`
4. **Layer 3 (Presentation):** `companion-ui` (`gpui`, `pulldown-cmark`, `ttf-parser`) -> `companion-core`, `companion-progress`, `companion-heartbeat`, `companion-emotion`. Never depends on `storage`, `engine`, or Tokio service crates.
5. **Layer 4 (Composition Root):** `companion` (`crates/app`) wires all 15 crates + `gpui`.

## Root-Cause Dependency Graph (Issues)
- `ISS-001` (SQLite `INSERT OR REPLACE`) underlies `ISS-020` (calendar/routine/task/dependency integrity).
- `ISS-002`/`ISS-003`/`ISS-005` (PersonaManager lock/refresh/ownership) underlie `ISS-021` (persona beacon isolation) & `ISS-029` (UI hydration state).
- `ISS-010` (Engine SSE/root-URL/JSON) underlies `ISS-011` (Rig model URL/auth), `ISS-012` (CoV JSON/content), and `ISS-014`/`ISS-017` (Memory/Context JSON parsing).
- `ISS-008` (Progress cancellation semantics) underlies `ISS-019` (Library cancellable ingestion).
- `ISS-021`/`ISS-022`/`ISS-023` (Beacon scope/evaluator/startup EventBus) underlie `ISS-028`/`ISS-029` (Beacon UI visibility & actions).
