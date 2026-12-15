# Engineering Agent Roster

| Agent Identity | Role | Specialization | Write Access | Mandate |
|---|---|---|---|---|
| `orchestrator` | Chief Engineering Orchestrator | Governance, scheduling, integration, regression control | Coordinator | Owns issue lifecycle, wave scheduling, dual-review enforcement, and final integration. |
| `coding-specialist` | Permanent Independent Reviewer #1 (`a4f91da2`) | Rust architecture, DAG invariants, API/perf/idioms | Read-only | Independently evaluates every proposal & implementation across Waves 1–5; explicit `APPROVE`/`REJECT`. |
| `programming-bug-expert` | Permanent Independent Reviewer #2 (`25f8feca`) | Adversarial RCA, races, deadlocks, edge cases, state | Read-only | Challenges every proposal & implementation across Waves 1–5; explicit `APPROVE`/`REJECT`. |
| `specialist-engineer` | Dynamic Primary Owner (Waves 1–5) | Domain implementation & RCA (`fc44319e`, `82a6d6ec`, `e8616516`, `ac8937e5`, `7add6b4e`, `31eb37b8`) | Read-write | Writes failing pre-fix tests, formal 17-point proposals, and contract-bound fixes. |
| `verification-engineer` | Independent Verification Agent (Waves 1–5) | Differential checks, regression, mutation spots (`7ad576ff`, `8a6abb4b`, `9027c256`, `7ef7a485`, `a13df0ee`) | Read-write | Never the fix author; reproduces failures, kills manual mutants, runs `verify.sh`. |
| `certification-auditor` | Final Adversarial Certification Team (`ff492099`) | End-to-end codebase, record, & CI challenge | Read-only | Independently audited integrated `main`, `verify.sh`, and `--smoke-headless` for §22 verdict. |

## Discovery Auditors
- Initial 16-Crate E2E Discovery (5 read-only auditors): `08296771` (UI), `195df602` (Library/Verify/Heartbeat/Progress), `4d78806f` (Core/Storage/Engine), `a87ba900` (Memory/Emotion/Persona), `53ca2662` (Calendar/Beacons/Agents).
- Section 21 Continuous Secondary Discovery (2 read-only auditors): `1e486af5` (Concurrency, Lock Order & `repro_iss002` Stability), `f0486f2c` (Production Panic Surface & SQLite Migrations `001..006`).
