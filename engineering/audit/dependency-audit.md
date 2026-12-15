# Dependency & Supply-Chain Audit (Section 19)

- **Date (UTC):** 2026-12-15
- **Commit Audited:** `97592b0` (`main` after Wave 5 integration; `Cargo.toml` and `Cargo.lock` identical to Wave 4 commit `94c7931`, `0` diff verified)
- **Baseline Reference:** `8b60b5a` (`origin/main`)
- **Workspace License / Edition / MSRV:** `Apache-2.0` / Rust `2024` / `rust-version = "1.99.1"`
- **Toolchain:** `rustc 1.99.1` / `cargo 1.99.1`
- **Tooling Limitation:** Neither `cargo-audit` nor `cargo-deny` is installed in this environment (documented in `engineering/governance/capability-report.md`). CVE advisory scanning against RustSec could not be executed offline; audit below reflects `Cargo.toml`, `Cargo.lock`, and `cargo tree` inspection.

## 1. Lockfile & External Dependency Changes (`8b60b5a` -> `94c7931`)

- **Zero new external crates introduced.** `Cargo.lock` net crate set remained identical at **589 unique package nodes** across the workspace.
- **Only existing workspace dependencies were newly wired into member crates:**
  - `crates/memory/Cargo.toml`: moved `tokio = { workspace = true }` from `[dev-dependencies]` to `[dependencies]` (required for `tokio::sync::OnceCell` / async write gate in `ISS-014`).
  - `crates/beacons/Cargo.toml`: added `chrono-tz = { workspace = true }` and `rrule = { workspace = true }` (required for DST/recurrence parity in `ISS-021`).
  - `crates/ui/Cargo.toml`: added `chrono-tz = { workspace = true }` (required for per-event timezone formatting in `crates/ui/src/calendar/views.rs`, `ISS-028`).

## 2. Direct Workspace Inventory & Pinning Hygiene

Root `Cargo.toml` defines `[workspace.dependencies]` with strict `=` version pins for almost all 34 direct third-party crates (`gpui = "=0.2.2"`, `jamjet-engram = "=0.5.0"`, `atrium-emotion = "=0.4.0"`, `sqlx = "=0.8.6"`, `tokio = "=1.54.1"`, `reqwest = "=0.12.28"`, `axum = "=0.8.9"`, `rig-core`/`rig-agent = "=0.47.2"`, `lopdf = "=0.47.0"`, `pulldown-cmark = "=0.13.6"`, etc.).

Minor hygiene observations (non-blocking, tracked for backlog cleanup — no upgrades performed unprompted per V6 §19):

1. **Unused workspace dependency:** `Cargo.toml:70` declares `unicode-segmentation = "1.12"` (the only root workspace entry without an `=` pin); `crates/*/Cargo.toml` audit confirms **no member crate references it**.
2. **Direct non-workspace crate reference:** `crates/agents/Cargo.toml:9` declares `bytes = "1"` directly instead of pinning in `[workspace.dependencies]` (resolves cleanly to `bytes v1.12.2`, which is already pulled in by `tokio`, `reqwest`, and `http`).
3. **Dev-dependency inline pin:** `crates/ui/Cargo.toml:22` specifies `gpui = { version = "=0.2.2", features = ["test-support"] }` so `test-support` is scoped strictly to UI tests rather than release builds.

## 3. Duplicate Major Versions (`cargo tree -d`)

Inspecting `cargo tree -d` shows multi-version transitive splits driven predominantly by two heavy subtrees (`gpui v0.2.2` / `oo7 v0.5.0` desktop stack vs `lopdf v0.47.0` PDF parser vs `sqlx`/`rig`):

- **Crypto primitives:** `aes` (`0.8.4` via `oo7` vs `0.9.4` via `lopdf`), `sha2` (`0.10.9` vs `0.11.3`), `md-5` (`0.10.6` vs `0.11.0`), `digest` (`0.10.7` vs `0.11.3`), `cipher` (`0.4.4` vs `0.5.2`), `cbc` (`0.1.2` vs `0.2.1`), `base64` (`0.22.1` vs `0.23.1`), `getrandom` (`0.2.17`, `0.3.4`, `0.4.1`), `rand` (`0.8.8`, `0.9.5`, `0.10.5`).
- **Async / Desktop / Text transitive splits:** `async-channel` (`1.9.0` via `async-std` via `gpui_http_client` vs `2.5.0` via `smol`/`zbus`), `ashpd` (`0.11.1` vs `0.12.3`), `dirs` (`4.0.0`, `5.0.1`, `6.0.0`), `ttf-parser` (`0.20.0`, `0.21.1`, `0.25.1` — `gpui` fontdb/rustybuzz vs `companion-ui` direct `=0.25.1`), `rustix` (`0.38.44` vs `1.1.6`), `syn` (`1.0.109`, `2.0.119`, `3.0.10`), `thiserror` (`1.0.69` vs `2.0.21`), `toml_edit` (`0.22.27` vs `0.25.21`).
- **Assessment:** Expected for an upstream-pinned `gpui =0.2.2` + `lopdf =0.47.0` + `tokio/sqlx/rig` desktop binary; not resolvable without altering upstream dependencies (prohibited by V6 §19).

## 4. Compiler Warnings & License Compatibility

- **Future-incompatibility warning:** `proc-macro-error2 v2.0.1` (`gpui v0.2.2 -> stacksafe v0.1.4 -> stacksafe-macro v0.1.4 -> proc-macro-error2 v2.0.1`) emits a Cargo future-incompatibility notice. All first-party crates maintain `#![deny(missing_docs)]` and `#![forbid(unsafe_code)]` with zero clippy/rustdoc warnings.
- **License scan (`cargo tree --edges normal --format "{l}"`):**
  - Predominantly permissive (`MIT`, `Apache-2.0`, `BSD-2-Clause`, `BSD-3-Clause`, `ISC`, `Zlib`, `BSL-1.0`, `0BSD`, `CC0-1.0`, `Unlicense`, `Unicode-3.0`, `CDLA-Permissive-2.0`).
  - Dual-licensed: `self_cell v1.3.0` (`Apache-2.0 OR GPL-2.0-only`, compatible under `Apache-2.0`).
  - Weak file-level copyleft: `option-ext v0.2.0` (`MPL-2.0`, transitive via `dirs v6.0.0 -> dirs-sys v0.5.0`). No GPL-only or AGPL crates are present.

## 5. Disposition

- **No dependency changes warranted or authorized in Wave 5.** Existing `Cargo.lock` pins are preserved intact for reproducibility. Remaining items (`unicode-segmentation` cleanup, `bytes` workspace inheritance, offline `cargo-audit` scan in a networked/provisioned CI runner) are logged in `engineering/audit/residual-risk.md`.
