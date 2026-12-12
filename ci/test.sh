#!/usr/bin/env bash
# shellcheck disable=SC2016 # expected Markdown holds literal backticks
# shellcheck disable=SC2031 # the blocks' subshells keep work's top value
# Tests of the CI scripts against the fixtures in ci/testdata/, run by
# docker/ci.sh. Needs git, GNU date, awk and jq.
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

    check "paths to pure crates" "querion-core
querion-editor" "$(printf '%s\n' crates/querion-editor/src/state.rs crates/querion/src/main.rs \
        crates/querion-core/Cargo.toml crates/querion-editor/tests/main.rs docs/roadmap.md \
        crates/querion-editorx/src/lib.rs | crates_of_paths)"
    check "no pure crate in paths" "" "$(echo Cargo.lock | crates_of_paths)"

    decide 14 abc querion-editor >/dev/null
    check "due at 14 days with a change" 0 $?
    decide 13 abc querion-editor >/dev/null
    check "not due at 13 days" 1 $?
    decide 30 abc >/dev/null
    check "not due without a change" 1 $?
    decide 3 - "${crates[@]}" >/dev/null
    check "not due young, commit unknown" 1 $?
    check "due reason" "due: the last run is 20 days old and querion-core, querion-editor changed since" \
        "$(decide 20 abc querion-core querion-editor)"
    check "due reason, commit unknown" \
        "due: the last run is 14 days old and its commit is not recorded, so every pure crate counts as changed" \
        "$(decide 14 - "${crates[@]}")"

    check "summary" '## Mutants

| Crate | Missed | Timed out | Caught | Unviable |
|---|---|---|---|---|
| querion-core | 0 | 0 | 1 | 1 |
| querion-editor | 1 | 0 | 1 | 0 |

### Missed in querion-editor

- `crates/querion-editor/src/state.rs:10:5: replace State::x -> bool with true`' "$(summary "$fixtures/mutants")"
    check "summary of nothing" '## Mutants

No mutants were tested.' "$(summary "$work/none")"

    repo=$work/repo
    git init -q "$repo"
    g() { git -C "$repo" -c user.name=t -c user.email=t@t "$@"; }
    mkdir -p "$repo/crates/querion-core" "$repo/crates/querion-editor" "$repo/crates/querion" "$repo/docs/architecture"
    echo 1 >"$repo/crates/querion-core/a"
    g add -A && g commit -qm one
    first=$(g rev-parse --short HEAD)
    echo 1 >"$repo/crates/querion-editor/b"
    echo 1 >"$repo/crates/querion/c"
    g add -A && g commit -qm two
    testing_md=$repo/docs/architecture/testing.md
    today() { echo 2026-11-29; }

    echo "Last run: 2026-11-01 ($first)" >"$testing_md"
    check "due end to end" "last run: 2026-11-01 at $first (28 days ago)
changed crates: querion-editor
due: the last run is 28 days old and querion-editor changed since" "$(cmd_due)"
    check "changed since last" querion-editor "$(cmd_changed last 2>/dev/null)"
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

    divan_medians "$fixtures/divan.txt" >"$work/head1"
    divan_medians "$fixtures/divan-2.txt" >"$work/head2"
    divan_medians "$fixtures/divan-base.txt" >"$work/base1"
    divan_medians "$fixtures/divan-base-2.txt" >"$work/base2"
    check "timing table, two runs per tree" '
### typing: divan median

| Benchmark | Base | Head | Change | Noise |
|---|---|---|---|---|
| `cursor_move_1080p` | 1.600 ms | 1.400 ms | -12.5% | ±0.0% |
| `full_4k/backspace` | – | 3.300 ms | – | – |
| `full_4k/char` | – | 980.000 µs | – | ±0.0% |
| `open` | 50.000 ns | 50.000 ns | +0.0% (noise) | ±7.0% |
| `scroll/10` | 4.000 µs | 5.000 µs | +25.0% (noise) | ±12.5% |
| `scroll/100` | 40.000 µs | 50.000 µs | +25.0% | ±12.4% |' \
        "$(timing_table typing "$work/head1" "$work/head2" "$work/base1" "$work/base2")"

    : >"$work/none"
    check "timing table, one run per tree" '| `open` | 48.250 ns | 48.250 ns | +0.0% | – |' \
        "$(timing_table typing "$work/head1" "$work/none" "$work/head1" "$work/none" | grep open)"

    mkdir -p "$work/cmp/base" "$work/cmp/head"
    cp "$fixtures/divan.txt" "$work/cmp/head/typing.divan.txt"
    cp "$fixtures/divan-2.txt" "$work/cmp/head/typing.divan.2.txt"
    check "compare without base timings" '## Benchmarks, head

### typing: divan median

| Benchmark | Head | Noise |
|---|---|---|
| `cursor_move_1080p` | 1.400 ms | ±0.0% |
| `full_4k/backspace` | 3.300 ms | – |
| `full_4k/char` | 980.000 µs | ±0.0% |
| `open` | 50.000 ns | ±7.0% |
| `scroll/10` | 5.000 µs | ±0.0% |
| `scroll/100` | 50.000 µs | ±0.0% |' \
        "$(cmd_compare "$work/cmp/base" "$work/cmp/head" --out "$work/cmp/out")"

    cp "$fixtures/divan-base.txt" "$work/cmp/base/typing.divan.txt"
    cp "$fixtures/divan-base-2.txt" "$work/cmp/base/typing.divan.2.txt"
    check "compare with base timings" "## Benchmarks, base against head|| \`scroll/10\` | 4.000 µs | 5.000 µs | +25.0% (noise) | ±12.5% |" \
        "$(cmd_compare "$work/cmp/base" "$work/cmp/head" --out "$work/cmp/out" | sed -n '1p;/scroll\/10`/p' | paste -sd '|')"

    check "hot table" '### typing: hot functions by self time

| Share | Self | Function |
|---|---|---|
| 50.0% | 50 | `querion_core::rope::insert` |
| 25.0% | 25 | `querion_render::prepare` |
| 15.0% | 15 | `draw` |' "$(hot_table typing "$fixtures/stacks.folded" 3)"
    printf 'main;[perf-123.map] 3\nmain;[perf-456.map] 1\nmain;run 4\n' >"$work/jit.folded"
    check "hot table labels JIT code" '| 50.0% | 4 | `[JIT code]` |
| 50.0% | 4 | `run` |' "$(hot_table jit "$work/jit.folded" | tail -n 2)"
    check "hot table escapes" '| 10.0% | 10 | `core::str::<impl str>::len\|x` |' \
        "$(hot_table typing "$fixtures/stacks.folded" 4 | tail -n 1)"

    check "inlined frames above their mangled symbol" "do_lookup_x _dl_lookup_symbol_x resolve_map \
elf_machine_rela elf_dynamic_do_Rela _dl_relocate_object_no_relro _dl_relocate_object dl_main \
_dl_sysdep_start _dl_start_final _dl_start _start | next {closure#0} \
_RNCNvNtCsge7qAWDvFzv_10querion_ui4grid6colors0B5_ map grid_colors lines_in lines find_key_index \
_RNvMNtCsge7qAWDvFzv_10querion_ui10compositorNtB2_10Compositor5shape |" \
        "$(reorder_inlined <"$fixtures/perf-script.txt" |
            awk '/^\t/ { split($2, name, /[<+]/); printf "%s ", name[1]; next } !NF { printf "| " }' |
            sed 's/ $//')"
    check "headers and blank lines kept" "$(grep -c -v '^\t' "$fixtures/perf-script.txt")" \
        "$(reorder_inlined <"$fixtures/perf-script.txt" | grep -c -v '^\t')"

    awk 'BEGIN { for (i = 1; i <= 50000; i++) printf "main;work;function_%06d %d\n", i, i % 97 + 1 }' \
        >"$work/large.folded"
    hot_table large "$work/large.folded" >"$work/large.md"
    check "hot table of a large profile exits 0" 0 $?
    check "hot table of a large profile keeps its rows" 15 "$(grep -c '^| [0-9]' "$work/large.md")"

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

(
    # shellcheck source=ci/hetzner.sh
    source "$top/ci/hetzner.sh"
    set +e
    types=$fixtures/server-types.json

    check "mutants within the cap, best per vCPU first" "cx53 fsn1 0.04 16
cx43 fsn1 0.0256 8
cx43 nbg1 0.0256 8" "$(rank mutants 0.05 within <"$types")"
    check "mutants over the cap" "cpx51 ash 0.095 16" "$(rank mutants 0.05 over <"$types")"
    check "mutants with fewer vCPUs" "cpx31 fsn1 0.015 4" \
        "$(rank mutants 0.05 within 4 <"$types" | grep cpx31)"
    check "profile within the cap" "ccx23 fsn1 0.048 4" "$(rank profile 0.10 within <"$types")"
    check "profile over the cap" "ccx23 ash 0.12 4" "$(rank profile 0.10 over <"$types")"
    check "named type" "cx43 fsn1 0.0256 8
cx43 nbg1 0.0256 8" "$(rank cx43 "$(default_max_price cx43)" within <"$types")"
    check "nothing under a low cap" "" "$(rank mutants 0.01 within <"$types")"

    check "hours given" "cx43 fsn1 0.0256 8 3" "$(echo "cx43 fsn1 0.0256 8" | MAX_COST='' with_hours 3)"
    check "hours from the cost cap" "cx53 fsn1 0.04 16 20
cx43 fsn1 0.0256 8 24
ccx23 fsn1 0.048 4 16" "$(printf '%s\n' "cx53 fsn1 0.04 16" "cx43 fsn1 0.0256 8" "ccx23 fsn1 0.048 4" |
        MAX_COST=0.80 with_hours "")"
    check "exact hours from the cost cap" "x a 0.1 8 8" "$(echo "x a 0.1 8" | MAX_COST=0.80 with_hours "")"
    check "under one hour skipped" "x a 0.5 8 1" "$(printf '%s\n' "y a 0.9 8" "x a 0.5 8" | MAX_COST=0.80 with_hours "")"

    check "billed, under an hour" "Server cost: 1 h × 0.0256 EUR/h = 0.0256 EUR net" "$(billed 3180 0.0256)"
    check "billed, started hours" "Server cost: 3 h × 0.04 EUR/h = 0.1200 EUR net" "$(billed 7201 0.04)"
    check "billed, exact hours" "Server cost: 2 h × 0.04 EUR/h = 0.0800 EUR net" "$(billed 7200 0.04)"
    check "billed, at once" "Server cost: 1 h × 0.04 EUR/h = 0.0400 EUR net" "$(billed 0 0.04)"

    # A fake gh answering each run list with the next of the JSON
    # replies in $work/gh, one per line, through its --jq filter.
    gh() {
        local filter="" calls
        while [ $# -gt 0 ]; do
            [ "$1" = --jq ] && filter=$2
            shift
        done
        calls=$(($(cat "$work/gh-calls") + 1))
        echo "$calls" >"$work/gh-calls"
        sed -n "${calls}p" "$work/gh" | jq -r "$filter"
    }
    passed() {
        echo 0 >"$work/gh-calls"
        printf '%s\n' "$@" >"$work/gh"
        (GH_TOKEN=t GITHUB_REPOSITORY=o/r POLL=0 cmd_ci_passed abc123 "${minutes:-1}" 2>&1)
    }
    url='"url": "https://github.com/o/r/actions/runs/1"'
    check "ci passed" "CI passed on abc123: https://github.com/o/r/actions/runs/1" \
        "$(passed "[{\"status\": \"completed\", \"conclusion\": \"success\", $url}]")"
    check "ci waited for" "CI on abc123 is queued: https://github.com/o/r/actions/runs/1
CI on abc123 is in_progress: https://github.com/o/r/actions/runs/1
CI passed on abc123: https://github.com/o/r/actions/runs/1" "$(passed \
        "[{\"status\": \"queued\", \"conclusion\": null, $url}]" \
        "[{\"status\": \"in_progress\", \"conclusion\": \"\", $url}]" \
        "[{\"status\": \"completed\", \"conclusion\": \"success\", $url}]")"
    check "ci failed" "hetzner: CI on abc123 ended failure: https://github.com/o/r/actions/runs/1" \
        "$(passed "[{\"status\": \"completed\", \"conclusion\": \"failure\", $url}]")"
    passed "[{\"status\": \"completed\", \"conclusion\": \"cancelled\", $url}]" >/dev/null
    check "ci cancelled refused" 1 $?
    check "ci never run" "hetzner: no CI run on abc123: push it to master or run CI on it first" \
        "$(passed "[]")"
    check "ci still running at the limit" "CI on abc123 is in_progress: https://github.com/o/r/actions/runs/1
hetzner: CI on abc123 did not finish within 0 minutes" \
        "$(minutes=0 passed "[{\"status\": \"in_progress\", \"conclusion\": null, $url}]")"
    unset -f gh

) || { echo "FAIL: a block stopped early"; echo fail >>"$results"; }

(
    # shellcheck source=ci/slow-tests.sh
    source "$top/ci/slow-tests.sh"
    set +e

    check "seconds of s" 10 "$(seconds_of 10s)"
    check "seconds of m" 120 "$(seconds_of 2m)"
    check "seconds of ms" 0.5 "$(seconds_of 500ms)"
    seconds_of 10 >/dev/null
    check "duration without unit refused" 1 $?

    printf '[profile.default]\nslow-timeout = { period = "60s", terminate-after = 5 }\n\n[profile.mutants]\nfail-fast = true\nslow-timeout = { period = "10s", terminate-after = 2 }\n' >"$work/n1.toml"
    check "mutants limit" 20 "$(mutants_limit "$work/n1.toml")"
    printf '[profile.default]\nslow-timeout = { period = "60s", terminate-after = 5 }\n\n[profile.mutants]\nfail-fast = true\n' >"$work/n2.toml"
    (mutants_limit "$work/n2.toml" 2>/dev/null)
    check "mutants limit not set" 1 $?
    printf '[profile.mutants]\nslow-timeout = { period = "5s" }\n' >"$work/n3.toml"
    (mutants_limit "$work/n3.toml" 2>/dev/null)
    check "mutants limit without terminate-after" 1 $?
    cp "$work/n1.toml" "$work/n4.toml"
    printf '\n[[profile.mutants.overrides]]\nfilter = "test(x)"\nslow-timeout = "60s"\n' >>"$work/n4.toml"
    (mutants_limit "$work/n4.toml" 2>/dev/null)
    check "mutants overrides refused" 1 $?
    check "this repo's mutants limit is read" 0 "$( (mutants_limit "$top/.config/nextest.toml" >/dev/null) && echo 0)"

    check "slow tests of pure crates" "12.262 querion-editor::editor database_grid::rows_stop_at_the_cap
10.500 querion-core rope::tests::kept_edges_match_fresh_ones_with_a_tree" \
        "$(slow_tests "$fixtures/junit.xml" 10 querion-core querion-editor)"
    check "no slow tests under a high budget" "" "$(slow_tests "$fixtures/junit.xml" 13 querion-core querion-editor)"
    check "a crate name is matched whole" "" "$(slow_tests "$fixtures/junit.xml" 10 querion-edito querion)"

) || { echo "FAIL: a block stopped early"; echo fail >>"$results"; }

(
    # shellcheck source=docker/coverage.sh
    source "$top/docker/coverage.sh"
    set +e

    check "coverage per crate and total" "querion-core 12/15 80%
querion-empty 0/0 100%
querion-sql 1/3 33.3%
total 13/18 72.2%" "$(crate_lines <"$fixtures/llvm-cov.json")"
    check "coverage of no files" "total 0/0 100%" \
        "$(crate_lines <<<'{"data":[{"files":[]}]}')"

) || { echo "FAIL: a block stopped early"; echo fail >>"$results"; }

passed=$(grep -c pass "$results")
failed=$(grep -c fail "$results")
echo "ci/test.sh: $passed passed, $failed failed"
[ "$failed" -eq 0 ]
