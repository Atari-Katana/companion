# Wave 2 Independent Mutation Spot-Check Report (`ISS-010`..`ISS-019`)

- **Role:** Independent Verification Engineer (Sections 14 & 15)
- **Date (UTC):** `2026-12-15`
- **Method:** One-at-a-time manual mutation of fixed Wave 2 production paths, execution of the corresponding regression binary, confirmation of test failure (`KILLED`), immediate surgical revert, SHA-256 byte-for-byte restoration verification, and full `./scripts/verify.sh` re-run after all reverts.

---

## 1. Pre-Mutation & Post-Revert SHA-256 Checksums

| File | Pre-Mutation SHA-256 | Post-Revert SHA-256 | Status |
|---|---|---|---|
| [sse.rs](file:///home/davidjackson/companion/crates/engine/src/sse.rs) | `c50fde4e09484153230d6ff3b3bcdcb6721ace7db92e737d6bb51e206244e84d` | `c50fde4e09484153230d6ff3b3bcdcb6721ace7db92e737d6bb51e206244e84d` | **EXACT MATCH** |
| [pipeline.rs](file:///home/davidjackson/companion/crates/verify/src/pipeline.rs) | `b141daffb94021e4167d0c4b1a43502161c18f7304cb090cdc9e32622500922b` | `b141daffb94021e4167d0c4b1a43502161c18f7304cb090cdc9e32622500922b` | **EXACT MATCH** |
| [scanner.rs](file:///home/davidjackson/companion/crates/library/src/scanner.rs) | `a72965ad8d2ae976f9480e58f22b307c2601a722ebd2c2cdfbc53a790fc21837` | `a72965ad8d2ae976f9480e58f22b307c2601a722ebd2c2cdfbc53a790fc21837` | **EXACT MATCH** |

---

## 2. Spot-Check Results

### Spot-Check 1 — `ISS-010`: Emit `Finished` unconditionally on premature SSE EOF
- **Target:** [sse.rs](file:///home/davidjackson/companion/crates/engine/src/sse.rs#L101-L109)
- **Mutant Injected:** Replaced `if finish_reason.is_some() { ... } else { tx.send(Err(EngineError::Parse(...))) }` with unconditional `let _ = tx.send(Ok(StreamEvent::Finished { finish_reason })).await;`.
- **Command:** `cargo test -p companion-engine --test repro_wave2_engine`
- **Observed Result (`EXIT:101`):** `7 passed; 1 failed`
  - **KILLED by:** `repro_iss010_premature_tcp_eof_without_done_or_finish_reason_errors`
  - **Failure Output:**
    ```text
    thread 'repro_iss010_premature_tcp_eof_without_done_or_finish_reason_errors' (154900) panicked at crates/engine/tests/repro_wave2_engine.rs:117:5:
    premature EOF must error instead of emitting StreamEvent::Finished (saw_error=false, saw_finished=true)
    ```
- **Outcome:** **KILLED** — reverted immediately; SHA-256 verified (`c50fde4e...`).

### Spot-Check 2 — `ISS-012`: Swallow Step 4 cross-check parse failure as empty discrepancies
- **Target:** [pipeline.rs](file:///home/davidjackson/companion/crates/verify/src/pipeline.rs#L319-L322)
- **Mutant Injected:** Replaced `parse_cross_check_json(&raw).map_err(...)` with `Ok(parse_cross_check_json(&raw).unwrap_or_default())`.
- **Command:** `cargo test -p companion-verify --test repro_wave2_verify`
- **Observed Result (`EXIT:101`):** `6 passed; 1 failed`
  - **KILLED by:** `repro_iss012_step4_prose_non_json_must_not_emit_unrevised_hallucinated_draft`
  - **Failure Output:**
    ```text
    thread 'repro_iss012_step4_prose_non_json_must_not_emit_unrevised_hallucinated_draft' (155690) panicked at crates/verify/tests/repro_wave2_verify.rs:154:5:
    non-JSON prose in Step 4 silently returned Ok with unrevised hallucinated draft: Ok((false, 0, "HALLUCINATED DRAFT: Dreadnought serves on port 9999."))
    ```
- **Outcome:** **KILLED** — reverted immediately; SHA-256 verified (`b141daff...`).

### Spot-Check 3 — `ISS-018`: Remove `New`/`Failed` unchanged skip check in `LibraryScanner::scan_once`
- **Target:** [scanner.rs](file:///home/davidjackson/companion/crates/library/src/scanner.rs#L120-L129)
- **Mutant Injected:** Narrowed `matches!(rec.status, LibraryFileStatus::Ingested | LibraryFileStatus::New | LibraryFileStatus::Failed)` back to `rec.status == LibraryFileStatus::Ingested`.
- **Command:** `cargo test -p companion-library --test repro_wave2_library`
- **Observed Result (`EXIT:101`):** `7 passed; 1 failed`
  - **KILLED by:** `repro_iss018_unchanged_new_file_not_reannounced_on_subsequent_scans`
  - **Failure Output:**
    ```text
    thread 'repro_iss018_unchanged_new_file_not_reannounced_on_subsequent_scans' (156410) panicked at crates/library/tests/repro_wave2_library.rs:46:5:
    unchanged New file was re-announced on scan #3: ["notes.md"]
    ```
- **Outcome:** **KILLED** — reverted immediately; SHA-256 verified (`a72965ad...`).

---

## 3. Clean Revert & Post-Revert Gate Confirmation

- **Mutation Kill Rate:** `3 / 3` (`100%`)
- **Stray Mutations Remaining:** `0` (`sha256sum` exact match across all 3 files)
- **Post-Revert Full Verification (`./scripts/verify.sh`):** Executed after all reverts and report creation — **8/8 gates passed (`EXIT:0`)**.
