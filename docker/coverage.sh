#!/usr/bin/env bash
# Run by `make coverage` in the dev container: the workspace's tests
# under cargo-llvm-cov (the ignored MySQL 8.4 and Docker ones left out,
# and the million-row memory tests, which pass 300 s instrumented),
# an HTML report in coverage/html and the line coverage per crate and
# per file in coverage/summary.txt. Not part of CI. Arguments go to
# `cargo llvm-cov nextest`.
set -euo pipefail
shopt -s inherit_errexit

root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)

# "<crate> <covered>/<lines> <percent>%" per crate of the workspace, then
# the total, from the JSON export of `cargo llvm-cov report` on stdin.
crate_lines() {
    jq -r '
        def line: "\(.name) \(.covered)/\(.count) \(if .count == 0 then 100 else (.covered * 1000 / .count | floor) / 10 end)%";
        [.data[0].files[]
            | select(.filename | test("/crates/[^/]+/"))
            | {name: (.filename | capture("/crates/(?<c>[^/]+)/").c),
               count: .summary.lines.count,
               covered: .summary.lines.covered}]
        | (group_by(.name)[]
            | {name: .[0].name, count: (map(.count) | add), covered: (map(.covered) | add)}
            | line),
          ({name: "total", count: (map(.count) | add // 0), covered: (map(.covered) | add // 0)}
            | line)'
}

main() {
    local out=$root/coverage status=0
    cd "$root"
    rm -rf "$out"
    mkdir -p "$out"
    cargo llvm-cov nextest --locked --workspace --no-fail-fast --no-tests=warn --no-report \
        -E 'not test(/a_million_rows_/)' "$@" ||
        status=$?
    cargo llvm-cov report --html --output-dir "$out"
    cargo llvm-cov report --json --summary-only --output-path "$out/coverage.json"
    {
        crate_lines <"$out/coverage.json"
        echo
        cargo llvm-cov report --summary-only
    } >"$out/summary.txt"
    crate_lines <"$out/coverage.json"
    echo "coverage/summary.txt, coverage/html/index.html"
    if [ "$status" -ne 0 ]; then
        echo "coverage: some tests failed; the report counts the lines of those that ran" >&2
    fi
    return "$status"
}

if [[ "${BASH_SOURCE[0]}" == "$0" ]]; then
    main "$@"
fi
