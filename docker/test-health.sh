#!/usr/bin/env bash
# Run by `make test-health` in the dev container: times each `make ci`
# step, runs the nextest suite RUNS times at twice the CPU count in test
# threads and reports flaky, broken and slow tests. Changes nothing in
# the workspace.
set -uo pipefail

runs=${1:-10}
case "$runs" in
    '' | *[!0-9]* | 0) echo "RUNS must be a positive number, got '$runs'" >&2; exit 2 ;;
esac
threads=$(($(nproc) * 2))
root=$(cd "$(dirname "$0")/.." && pwd)
# nextest keeps its store under the workspace's target/, not CARGO_TARGET_DIR.
reports="$root/target/nextest/health"
junit="$reports/junit.xml"
work=$(mktemp -d)
cleanup() {
    rm -rf "$work" "$reports"
    rmdir "$root/target/nextest" "$root/target" 2>/dev/null
}
trap cleanup EXIT
steps_failed=0

step() {
    local name=$1
    shift
    local start end status
    start=$(date +%s.%N)
    "$@" >"$work/step.log" 2>&1
    status=$?
    end=$(date +%s.%N)
    printf '%s\t%s\t%s\n' "$name" "$(awk -v a="$start" -v b="$end" 'BEGIN { printf "%.1f", b - a }')" "$status" >>"$work/steps.tsv"
    if [ "$status" -ne 0 ]; then
        steps_failed=1
        echo "$name failed (exit $status):" >&2
        tail -n 30 "$work/step.log" >&2
    fi
}

echo "timing the make ci steps"
step "cargo fmt --check" cargo fmt --all --check
step "cargo clippy" cargo clippy --locked --workspace --all-targets -- -D warnings
step "nextest build" cargo nextest run --locked --workspace --no-run
step "nextest run" cargo nextest run --locked --workspace --profile ci --no-tests=warn
step "doc tests" cargo test --locked --workspace --doc
step "cargo deny" cargo deny check

for i in $(seq 1 "$runs"); do
    echo "test run $i of $runs, $threads test threads"
    rm -f "$junit"
    start=$(date +%s.%N)
    cargo nextest run --locked --workspace --profile health --no-tests=warn \
        --test-threads "$threads" >"$work/run.log" 2>&1
    status=$?
    end=$(date +%s.%N)
    awk -v a="$start" -v b="$end" -v s="$status" 'BEGIN { printf "%.1f\t%s\n", b - a, s }' >>"$work/runs.tsv"
    if [ -f "$junit" ]; then
        cp "$junit" "$work/run-$i.xml"
    else
        echo "run $i wrote no report (exit $status):" >&2
        tail -n 30 "$work/run.log" >&2
    fi
done

python3 -I - "$work" "$runs" "$threads" <<'EOF'
import statistics
import sys
import xml.etree.ElementTree as ET
from pathlib import Path

work, runs, threads = Path(sys.argv[1]), int(sys.argv[2]), int(sys.argv[3])

print("\n## make ci steps\n")
for line in (work / "steps.tsv").read_text().splitlines():
    name, secs, status = line.split("\t")
    note = "" if status == "0" else f"  (failed, exit {status})"
    print(f"  {name:<20} {float(secs):6.1f} s{note}")

print(f"\n## Test runs ({runs} at {threads} test threads)\n")
for i, line in enumerate((work / "runs.tsv").read_text().splitlines(), 1):
    secs, status = line.split("\t")
    note = "" if status == "0" else f"  (exit {status})"
    print(f"  run {i:<3} {float(secs):6.1f} s{note}")

def first_message(text):
    lines = [line.strip() for line in text.splitlines() if line.strip()]
    for i, line in enumerate(lines):
        if "panicked at" not in line:
            continue
        where = line.split("panicked at", 1)[1].strip().rstrip(":")
        for after in lines[i + 1 :]:
            if "panicked at" not in after:
                return f"{after} ({where})"
        return line
    return lines[0] if lines else ""

times = {}
failures = {}
reports = 0
for i in range(1, runs + 1):
    path = work / f"run-{i}.xml"
    if not path.exists():
        continue
    reports += 1
    for case in ET.parse(path).getroot().iter("testcase"):
        test = f"{case.get('classname')} {case.get('name')}"
        times.setdefault(test, []).append(float(case.get("time", "0")))
        failed = case.find("failure")
        if failed is None:
            failed = case.find("error")
        if failed is not None:
            parts = [failed.get("message"), failed.text, case.findtext("system-err")]
            failures.setdefault(test, []).append(first_message("\n".join(p for p in parts if p)))

if reports < runs:
    print(f"\n  {runs - reports} run(s) wrote no report")

def report(title, tests):
    print(f"\n## {title}\n")
    if not tests:
        print("  none")
    for test in sorted(tests):
        messages = failures[test]
        print(f"  {test}: failed {len(messages)} of {reports}")
        print(f"    {messages[0]}")

report("Flaky (failed in some runs)", [t for t, m in failures.items() if len(m) < reports])
report("Broken (failed in every run)", [t for t, m in failures.items() if len(m) == reports])

print("\n## Slowest tests (median)\n")
medians = sorted(((statistics.median(v), max(v), t) for t, v in times.items()), reverse=True)
for median, slowest, test in medians[:15]:
    print(f"  {median:6.2f} s  (max {slowest:6.2f} s)  {test}")
print(f"\n  {len(times)} tests")
EOF
report=$?

[ "$steps_failed" -eq 0 ] && [ "$report" -eq 0 ]
