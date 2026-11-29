#!/usr/bin/env bash
# shellcheck disable=SC2016 # expected Markdown holds literal backticks
# Tests of the CI scripts against the fixtures in ci/testdata/, run by
# docker/ci.sh. Needs git, GNU date and awk.
set -uo pipefail

top=$(cd "$(dirname "$0")/.." && pwd)
fixtures=$top/ci/testdata
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
results=$work/results
: >"$results"

check() {
    local name=$1 want=$2 got=$3
    if [ "$want" = "$got" ]; then
        echo pass >>"$results"
    else
        echo fail >>"$results"
        printf 'FAIL %s\n--- want\n%s\n--- got\n%s\n' "$name" "$want" "$got"
    fi
}

(
    # shellcheck source=ci/mutants-due.sh
    source "$top/ci/mutants-due.sh"
    set +e

    printf 'x\n\nLast run: 2026-11-29 (2c4d0b6)\n\nLast run: 2020-01-01\n' >"$work/t1.md"
    check "last run with commit" "2026-11-29 2c4d0b6" "$(last_run "$work/t1.md")"
    printf 'Last run: 2026-10-31\n' >"$work/t2.md"
    check "last run, date only" "2026-10-31 -" "$(last_run "$work/t2.md")"
    printf 'Last run: 2026-10-31 (not a commit)\n' >"$work/t3.md"
    check "last run, no hex commit" "2026-10-31 -" "$(last_run "$work/t3.md")"
    printf 'no record\n' >"$work/t4.md"
    last_run "$work/t4.md" >/dev/null
    check "no last run line" 1 $?

    check "epoch day" 0 "$(days_of 1970-01-01)"
    check "days between" 29 $(($(days_of 2026-11-29) - $(days_of 2026-10-31)))
    check "leap day counted" 2 $(($(days_of 2024-03-01) - $(days_of 2024-02-28)))
    days_of 2026-13-01 >/dev/null
    check "month 13 refused" 1 $?
    days_of 2026-11 >/dev/null
    check "short date refused" 1 $?

    check "paths to pure crates" "glyph-core
glyph-editor" "$(printf '%s\n' crates/glyph-editor/src/state.rs crates/glyph/src/main.rs \
        crates/glyph-core/Cargo.toml crates/glyph-editor/tests/main.rs docs/roadmap.md \
        crates/glyph-editorx/src/lib.rs | crates_of_paths)"
    check "no pure crate in paths" "" "$(echo Cargo.lock | crates_of_paths)"

    decide 14 abc glyph-editor >/dev/null
    check "due at 14 days with a change" 0 $?
    decide 13 abc glyph-editor >/dev/null
    check "not due at 13 days" 1 $?
    decide 30 abc >/dev/null
    check "not due without a change" 1 $?
    decide 3 - "${crates[@]}" >/dev/null
    check "not due young, commit unknown" 1 $?
    check "due reason" "due: the last run is 20 days old and glyph-core, glyph-editor changed since" \
        "$(decide 20 abc glyph-core glyph-editor)"
    check "due reason, commit unknown" \
        "due: the last run is 14 days old and its commit is not recorded, so every pure crate counts as changed" \
        "$(decide 14 - "${crates[@]}")"

    check "summary" '## Mutants

| Crate | Missed | Timed out | Caught | Unviable |
|---|---|---|---|---|
| glyph-core | 0 | 0 | 1 | 1 |
| glyph-editor | 1 | 0 | 1 | 0 |

### Missed in glyph-editor

- `crates/glyph-editor/src/state.rs:10:5: replace State::x -> bool with true`' "$(summary "$fixtures/mutants")"
    check "summary of nothing" '## Mutants

No mutants were tested.' "$(summary "$work/none")"

    repo=$work/repo
    git init -q "$repo"
    g() { git -C "$repo" -c user.name=t -c user.email=t@t "$@"; }
    mkdir -p "$repo/crates/glyph-core" "$repo/crates/glyph-editor" "$repo/crates/glyph" "$repo/docs/architecture"
    echo 1 >"$repo/crates/glyph-core/a"
    g add -A && g commit -qm one
    first=$(g rev-parse --short HEAD)
    echo 1 >"$repo/crates/glyph-editor/b"
    echo 1 >"$repo/crates/glyph/c"
    g add -A && g commit -qm two
    testing_md=$repo/docs/architecture/testing.md
    today() { echo 2026-11-29; }

    echo "Last run: 2026-11-01 ($first)" >"$testing_md"
    check "due end to end" "last run: 2026-11-01 at $first (28 days ago)
changed crates: glyph-editor
due: the last run is 28 days old and glyph-editor changed since" "$(cmd_due)"
    check "changed since last" glyph-editor "$(cmd_changed last 2>/dev/null)"
    check "changed since HEAD" "" "$(cmd_changed HEAD 2>/dev/null)"

    echo "Last run: 2026-11-20 ($first)" >"$testing_md"
    (cmd_due >/dev/null)
    check "not due end to end" 2 $?

    echo "Last run: 2026-11-01" >"$testing_md"
    check "changed since last, no commit" "$(printf '%s\n' "${crates[@]}")" "$(cmd_changed last 2>/dev/null)"

) || { echo "FAIL: a block stopped early"; echo fail >>"$results"; }

(
    # shellcheck source=docker/bench-profile.sh
    source "$top/docker/bench-profile.sh"
    set +e

    check "executable of a bench" /home/dev/target/release/deps/typing-3 \
        "$(executable_of typing <"$fixtures/cargo-bench.json")"
    check "stem with filter" "typing-full_4k_char" "$(stem_of typing 'full_4k/char')"
    check "stem without filter" typing "$(stem_of typing '')"

    check "divan medians" "cursor_move_1080p	1400000.000000
full_4k/backspace	3300000.000000
full_4k/char	980000.000000
open	48.250000
scroll/10	5000.000000
scroll/100	50000.000000" "$(divan_medians "$fixtures/divan.txt")"

    divan_medians "$fixtures/divan-base.txt" >"$work/base"
    divan_medians "$fixtures/divan.txt" >"$work/head"
    check "timing table" '
### typing: divan median

| Benchmark | Base | Head | Change |
|---|---|---|---|
| `cursor_move_1080p` | 1.600 ms | 1.400 ms | -12.5% |
| `full_4k/backspace` | – | 3.300 ms | – |
| `full_4k/char` | – | 980.000 µs | – |
| `open` | 48.250 ns | 48.250 ns | +0.0% |
| `scroll/10` | – | 5.000 µs | – |
| `scroll/100` | – | 50.000 µs | – |' "$(timing_table typing "$work/base" "$work/head")"

    check "hot table" '### typing: hot functions by self time

| Share | Self | Function |
|---|---|---|
| 50.0% | 50 | `glyph_core::rope::insert` |
| 25.0% | 25 | `glyph_render::prepare` |
| 15.0% | 15 | `draw` |' "$(hot_table typing "$fixtures/stacks.folded" 3)"
    check "hot table escapes" '| 10.0% | 10 | `core::str::<impl str>::len\|x` |' \
        "$(hot_table typing "$fixtures/stacks.folded" 4 | tail -n 1)"

) || { echo "FAIL: a block stopped early"; echo fail >>"$results"; }

(
    # shellcheck source=ci/pins.sh
    source "$top/ci/pins.sh"
    set +e

    check "workflow pins" "actions/checkout v7 https://github.com/actions/checkout
docker/build-push-action v7 https://github.com/docker/build-push-action
github/codeql-action/init v3 https://github.com/github/codeql-action
actions/cache/restore v6 https://github.com/actions/cache" "$(workflow_pins "$fixtures/workflow.yml")"
    check "script pins" "hcloud v1.71.0 https://github.com/hetznercloud/cli
actions-runner v2.338.2 https://github.com/actions/runner" "$(script_pins "$fixtures/launcher.sh")"
    check "pins grouped by file" "a v1 u f1,f2
b v2 w f1" "$(printf 'b v2 w f1\na v1 u f1\na v1 u f2\na v1 u f1\n' | group)"
    check "newest tag" v2.10.0 "$(printf '%s\n' v2.9.1 v2.10.0 v3.0.0-rc.1 latest v1 | newest_tag)"
    check "major pin current" current "$(pin_status v7 v7.2.0)"
    check "major pin behind" "v8.0.1 available" "$(pin_status v7 v8.0.1)"
    check "full pin current" current "$(pin_status v1.71.0 v1.71.0)"
    check "full pin behind" "v1.72.0 available" "$(pin_status v1.71.0 v1.72.0)"
    check "no tags" "no release tags" "$(pin_status v1 "")"

) || { echo "FAIL: a block stopped early"; echo fail >>"$results"; }

passed=$(grep -c pass "$results")
failed=$(grep -c fail "$results")
echo "ci/test.sh: $passed passed, $failed failed"
[ "$failed" -eq 0 ]
