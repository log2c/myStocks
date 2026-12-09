#!/usr/bin/env bash
set -euo pipefail
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$root"

if ! git remote get-url upstream >/dev/null 2>&1; then
  git remote add upstream https://github.com/bensema/gotdx.git
fi
git fetch upstream
git merge --no-edit upstream/main

go mod download
(cd rust/tools && go mod download)
(cd rust/tools && go run ./cmd/rustport inventory -out ../parity/inventory.json)
(cd rust && cargo run -p xtask -- sync)
(cd rust && cargo run -p xtask -- status)
(cd rust && cargo test --workspace --features blocking)
(cd rust && cargo run -p xtask -- check)
echo "upstream sync complete; review rust/parity/DRIFT.md and update upstream.lock"
