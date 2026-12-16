# Coverage Register

Tracks inspected subsystems, implemented scenario coverage, and latest executed Modes A/B/C.

| Subsystem | Inspected Modules | Scenario IDs | Mode A (`20261216T063815Z`) | Mode B Live (`20261216T064344Z`) | Mode C Stress (`20261216T064115Z`) |
|---|---|---|---|---|---|
| Conversation & Turn Coordinator | `turn_coordinator.rs`, `turn_lifecycle.rs`, `turn_runner.rs`, `commands_conv.rs`, `repo_chat.rs` | `CONV-001`..`CONV-020` | `61/61` (`97.6%`, STRONG; `CONV-009` fail) | `25/61` (`92.0%`, CRITICAL FAILURE; `CONV-002`, `CONV-016` fail) | `5/61` (`5/5` PASS) |
| Engram Memory & Consolidation | `crates/memory/src/{service,vector_store,embedder,llm_adapter}.rs` | `MEM-001`..`MEM-025` | `41/41` (`92.5%`, STRONG; `MEM-003`, `MEM-006`, `MEM-018` fail) | `15/41` (`INSUFFICIENT EVIDENCE`; `MEM-002`, `MEM-006` fail) | `1/41` (`1/1` PASS) |
| Chain of Verification | `crates/verify/src/{pipeline,helpers}.rs`, `verify_runner.rs`, `repo_verify.rs` | `COVE-001`..`COVE-020` | `39/39` (`100.0%`, STRONG) | `19/39` (`80.4%`, CRITICAL FAILURE; `COVE-001/003/008/013` fail/partial) | `1/39` (`1/1` PASS) |
| Emotional State & Persona | `crates/emotion/src/{session,mapper,llm_appraisal,prompt}.rs`, `crates/persona/src/{manager,manager_emotion}.rs` | `EMO-001`..`EMO-020` | `27/27` (`89.7%`, PARTIAL; `EMO-006`, `EMO-007`, `EMO-016` fail) | `3/27` (`3/3` PASS; `INSUFFICIENT EVIDENCE`) | `0/27` (Skipped) |
| Context Assembly & Classification | `crates/context/src/{assembler,history,classifier,token_counter}.rs` | `CTX-001`..`CTX-020` | `25/25` (`87.5%`, CRITICAL FAILURE; `CTX-005/013/014` fail) | `1/25` (`1/1` PASS; `INSUFFICIENT EVIDENCE`) | `0/25` (Skipped) |
| Cross-System & Stress | All crates above + `heartbeat`, `signals`, `calendar`, `agents` | `INT-001`..`INT-015` | `34/34` (`100.0%`, STRONG) | `9/34` (`INSUFFICIENT EVIDENCE`; `INT-001`, `INT-003` fail) | `15/34` (`15/15` PASS; `100.0%` STRONG) |

**Total Corpus:** `120` scenarios (`227` weighted assertions).
- **Mode A Overall:** `120/120` executed (`100.0%` coverage), `214` PASS, `13` FAIL (`10` defect scenarios).
- **Mode B Live Overall:** `29/120` live scenarios executed (`31.7%` assertion coverage), `60` PASS, `11` FAIL, `1` PARTIAL, `155` SKIPPED.
- **Mode C Stress Overall:** `10/120` stress scenarios executed (`9.7%` assertion coverage), `22` PASS, `0` FAIL, `205` SKIPPED.
