#!/usr/bin/env bash
# Every check of `make ci`, run in the dev container by `make ci` and by
# the CI workflow. Formats the code first; --check checks the formatting
# instead, as the workflow must not change the tree.
set -euo pipefail

fmt=(cargo fmt --all)
case "${1:-}" in
    '') ;;
    --check) fmt+=(--check) ;;
    *) echo "usage: docker/ci.sh [--check]" >&2; exit 2 ;;
esac

cd "$(dirname "$0")/.."

run() {
    echo "\$ $*"
    "$@"
}

run "${fmt[@]}"
run shellcheck -x ci/*.sh docker/*.sh docker/arch/*.sh
run ci/test.sh
run cargo clippy --locked --workspace --all-targets -- -D warnings
run cargo nextest run --locked --workspace --profile ci --no-tests=warn
# nextest keeps its store under the workspace's target/, not CARGO_TARGET_DIR.
run ci/slow-tests.sh target/nextest/ci/junit.xml
run cargo test --locked --workspace --doc
run cargo deny check
