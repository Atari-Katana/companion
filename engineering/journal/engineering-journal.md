# Engineering Journal (Append-Only)

## 2026-12-15 — Phase 0 Initialization
- Established V6 closed-loop governance and persistent directory under `engineering/`.
- Key observation from initial baseline: all 8 `./scripts/verify.sh` gates pass on `8b60b5a`, yet 31 high-impact E2E defects exist because existing tests either mock happy paths (`Axum` JSON responses without markdown fences/split UTF-8/truncated TCP EOF), skip multi-tick time evolution (1s `EmotionTickSubscriber` + `CircadianModulator` saturation, 10s `LibraryScanner` hash loop), or test `UiEvent` mutations without clicking/typing in the `390px` inspector or `ChatComposer`.
- Important constraint discovered in `scripts/verify.sh` Gate 6: every `.md` file in the entire repository (including `engineering/**/*.md`) must stay `<= 500` lines. Proposals and reviews will be scoped per wave to stay well under 500 lines.
