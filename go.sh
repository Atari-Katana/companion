#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
cd "$ROOT"

export RUST_LOG="${RUST_LOG:-info}"

PROFILE="${COMPANION_PROFILE:-dev}"
PROFILE_ARGS=()
if [[ "$PROFILE" == "release" ]]; then
    PROFILE_ARGS=(--release)
fi

exec cargo run ${PROFILE_ARGS[@]+"${PROFILE_ARGS[@]}"} -p companion -- "$@"
