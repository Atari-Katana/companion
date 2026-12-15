# Engineering Agent Roster

| Agent Identity | Role | Specialization | Write Access | Mandate |
|---|---|---|---|---|
| `orchestrator` | Chief Engineering Orchestrator | Governance, scheduling, integration, regression control | Coordinator | Owns issue lifecycle, wave scheduling, dual-review enforcement, and final integration. |
| `coding-specialist` | Permanent Independent Reviewer #1 | Rust architecture, DAG invariants, API/perf/idioms | Read-only | Independently evaluates every proposal and implementation diff; explicit `APPROVE`/`REJECT`. |
| `programming-bug-expert` | Permanent Independent Reviewer #2 | Adversarial RCA, races, deadlocks, edge cases, state | Read-only | Attempts to disprove proposals/implementations; checks test rigor; explicit `APPROVE`/`REJECT`. |
| `specialist-engineer` | Dynamic Primary Owner (per wave) | Wave 1-4 domain implementation & RCA | Read-write | Writes failing pre-fix tests, formal 17-point proposals, and contract-bound fixes. |
| `verification-engineer` | Independent Verification Agent | Differential checks, regression, stress, mutation spots | Read-write | Never the fix author; reproduces failures, verifies post-fix behavior, runs `verify.sh`. |
| `certification-auditor` | Final Adversarial Certification Team | End-to-end codebase & record challenge | Read-write | Audits integrated `main`, tests, benchmarks, and `engineering/` records for final verdict. |

## Initial Discovery Auditors (Pre-V6 Baseline Audit)
- `08296771-d6f5-4b57-8dd6-6a6c1faf8226` — UI End-to-End Reviewer (`crates/ui/src/**`)
- `195df602-1d3e-43c0-952b-9f2e67267162` — Library/Verify/Heartbeat/Progress Reviewer
- `4d78806f-8e84-4731-8407-3930a3dc2559` — Core/Storage/Engine Reviewer
- `a87ba900-d46c-4a1c-aa02-dfce8cf7eb12` — Memory/Emotion/Persona/Context Reviewer
- `53ca2662-16c7-4668-8c43-3ea8fa462923` — Calendar/Beacons/Agents Reviewer
