#!/usr/bin/env bash
# cargo mutants over the pure crates, run by `make mutants` in the
# mutants compose service. Arguments go to cargo mutants, except
# --changed-since <rev|last>, which keeps the crates changed since rev
# (last: the commit of the last run in docs/architecture/testing.md).
set -euo pipefail

# ci/mutants-due.sh reads the pure crates from this line.
crates=(querion-core querion-editor querion-config querion-db-protocol querion-lsp querion-remote querion-sql querion-syntax)
mib=1048576
# One worker over querion-editor (2026-11-04): memory.peak and its /tmp
# copy with target dir, each plus 25 %.
worker_memory=$((3200 * mib))
worker_disk=$((1600 * mib))
reserve=$((2048 * mib))
floor=$((1024 * mib))
max_jobs=8
cpus_per_job=4
# Largest peak RSS of a test process without mutations (568 MiB, 2026-12-03),
# times 2, rounded up to whole GiB: MUTANTS_TEST_MEM overrides it.
test_memory_gib=2
cgroup=/sys/fs/cgroup

gib() {
    awk -v b="$1" 'BEGIN { printf "%.1f GiB", b / 1073741824 }'
}

free_bytes() {
    df -Pk -- "$1" | awk 'NR == 2 { printf "%d", $4 * 1024 }'
}

no_limit=false
user_jobs=""
changed_since=""
since_given=false
lists=false
args=()
prev=""
for arg in "$@"; do
    case "$prev" in
        --jobs | -j) user_jobs=$arg ;;
        --changed-since) changed_since=$arg; prev=""; continue ;;
    esac
    case "$arg" in
        --no-memory-limit) no_limit=true; prev=$arg; continue ;;
        --changed-since) since_given=true; prev=$arg; continue ;;
        --changed-since=*) since_given=true; changed_since=${arg#--changed-since=}; prev=$arg; continue ;;
        --list | --list-files) lists=true ;;
        --jobs=*) user_jobs=${arg#--jobs=} ;;
        -j?*) user_jobs=${arg#-j} ;;
    esac
    args+=("$arg")
    prev=$arg
done
if [ "$since_given" = true ] && [ -z "$changed_since" ]; then
    echo "--changed-since needs a revision, or last for the last run's commit" >&2
    exit 2
fi

if [ -n "$changed_since" ]; then
    changed=$("$(dirname "$0")/../ci/mutants-due.sh" changed "$changed_since")
    if [ -z "$changed" ]; then
        echo "nothing to mutate"
        exit 0
    fi
    mapfile -t crates <<<"$changed"
fi

limit=$(cat "$cgroup/memory.max" 2>/dev/null || echo max)
case "$limit" in
    '' | max | 0)
        if [ "$no_limit" = false ]; then
            echo "mutants runs only with a memory limit: run it with make mutants, or pass --no-memory-limit" >&2
            exit 1
        fi
        memory=$(awk '/^MemTotal:/ { printf "%d", $2 * 1024 }' /proc/meminfo)
        echo "no memory limit; $(gib "$memory") of memory"
        ;;
    *)
        memory=$limit
        echo "memory limit $(gib "$memory")"
        ;;
esac

tmp=${TMPDIR:-/tmp}
free=$(free_bytes "$tmp")
cpus=$(nproc)
jobs_args=()
if [ -n "$user_jobs" ]; then
    jobs=$user_jobs
    case "$jobs" in '' | *[!0-9]* | 0) jobs=1 ;; esac
else
    spare=$((free > reserve ? free - reserve : 0))
    jobs=$((cpus / cpus_per_job))
    jobs=$((memory / worker_memory < jobs ? memory / worker_memory : jobs))
    jobs=$((spare / worker_disk < jobs ? spare / worker_disk : jobs))
    jobs=$((jobs > max_jobs ? max_jobs : jobs))
    jobs=$((jobs < 1 ? 1 : jobs))
    jobs_args=(--jobs "$jobs")
fi

if [ "$lists" = false ]; then
    needed=$((jobs * worker_disk + reserve))
    if [ "$free" -lt "$needed" ]; then
        echo "$jobs jobs need $(gib "$needed") free in $tmp ($(gib "$worker_disk") per job and $(gib "$reserve") to spare), $(gib "$free") is free" >&2
        exit 1
    fi
fi

host=$(rustc -vV | awk '/^host:/ { print $2 }')
runner_var=CARGO_TARGET_$(tr 'a-z-' 'A-Z_' <<<"$host")_RUNNER
if [ -n "${!runner_var:-}" ]; then
    echo "$runner_var is already set; mutants runs each test under its own runner to limit its memory" >&2
    exit 1
fi
test_memory=${MUTANTS_TEST_MEM:-$test_memory_gib}
case "$test_memory" in
    '' | *[!0-9]* | 0)
        echo "MUTANTS_TEST_MEM must be a whole number of GiB, not $test_memory" >&2
        exit 2
        ;;
esac
test_data=$((test_memory * 1024 * mib))
echo "data memory limit per test process: $test_memory GiB"

threads=$((cpus / jobs > 1 ? cpus / jobs : 1))
echo "$(gib "$free") free in $tmp; jobs: $jobs, test threads per job: $threads"

command=(cargo mutants)
for crate in "${crates[@]}"; do
    command+=(-p "$crate")
done
command+=("${jobs_args[@]}" "${args[@]}")
echo "\$ ${command[*]}"

# Parallel workers sharing one target dir test each other's builds: each
# copy of the tree needs its own.
env -u CARGO_TARGET_DIR NEXTEST_PROFILE=mutants NEXTEST_TEST_THREADS="$threads" \
    "$runner_var=$(cd "$(dirname "$0")" && pwd)/test-limit.sh" QUERION_TEST_DATA="$test_data" \
    "${command[@]}" &
pid=$!

low_disk=false
watch() {
    while kill -0 "$pid" 2>/dev/null; do
        if [ "$(free_bytes "$tmp")" -lt "$floor" ]; then
            # cargo-mutants stops its workers and keeps mutants.out/ on SIGINT.
            kill -INT "$pid" 2>/dev/null || true
            echo low > "$tmp/querion-mutants-low-disk"
            return
        fi
        sleep 5
    done
}
rm -f "$tmp/querion-mutants-low-disk"
watch &
watcher=$!
trap 'kill -INT "$pid" 2>/dev/null || true' INT TERM

status=0
wait "$pid" || status=$?
kill "$watcher" 2>/dev/null || true
wait "$watcher" 2>/dev/null || true
if [ -e "$tmp/querion-mutants-low-disk" ]; then
    low_disk=true
    rm -f "$tmp/querion-mutants-low-disk"
fi

kills=$(awk '$1 == "oom_kill" { print $2 }' "$cgroup/memory.events" 2>/dev/null || true)
if [ -n "$kills" ] && [ "$kills" -gt 0 ]; then
    echo "the memory limit killed $kills processes; their mutants show as caught or unviable"
fi
# A test that nextest already stopped for its time may still abort on the
# limit while it is terminated; its mutant counts as a timeout.
aborts=0
for log in mutants.out/log/*.log; do
    if [ -e "$log" ] && grep -q "memory allocation of .* failed" "$log" && ! grep -q "TIMEOUT" "$log"; then
        aborts=$((aborts + 1))
    fi
done
if [ "$aborts" -gt 0 ]; then
    echo "$aborts tests ran out of their $test_memory GiB; their mutants count as caught"
fi
if [ "$low_disk" = true ]; then
    echo "stopped: less than $(gib "$floor") free for the mutants' copies; mutants.out/ keeps the mutants tested so far" >&2
    exit 1
fi
case "$status" in
    0) ;;
    2) echo "some mutants were missed; see mutants.out/missed.txt" >&2 ;;
    3) echo "some mutants timed out; see mutants.out/timeout.txt" >&2 ;;
    4) echo "the tests fail without mutations; see mutants.out/log/baseline.log" >&2 ;;
    *) echo "${command[*]} failed (exit $status)" >&2 ;;
esac
exit "$status"
