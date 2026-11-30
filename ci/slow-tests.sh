#!/usr/bin/env bash
# Fails when a test of a pure crate (the list in docker/mutants.sh) ran
# longer than half the per-test limit of the nextest `mutants` profile,
# read from a nextest JUnit report; run by docker/ci.sh after the tests.
# A test that slow could time out in the baseline of a mutation run.
set -euo pipefail
shopt -s inherit_errexit

root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)

die() {
    echo "slow-tests: $*" >&2
    exit 1
}

# Seconds of a nextest duration such as "10s", "2m" or "500ms".
seconds_of() {
    awk -v d="$1" 'BEGIN {
        if (d ~ /^[0-9]+(\.[0-9]+)?ms$/) { sub(/ms$/, "", d); print d / 1000; exit }
        if (d ~ /^[0-9]+(\.[0-9]+)?s$/) { sub(/s$/, "", d); print d + 0; exit }
        if (d ~ /^[0-9]+(\.[0-9]+)?m$/) { sub(/m$/, "", d); print d * 60; exit }
        exit 1
    }'
}

# The seconds the `mutants` profile of a nextest config gives a test
# before killing it: period times terminate-after of its slow-timeout.
mutants_limit() {
    local config=$1 line period after seconds
    if grep -q '^[[:space:]]*\[\[profile\.mutants\.overrides\]\]' "$config"; then
        die "the mutants profile in $config has overrides, which this check does not apply"
    fi
    line=$(awk '
        /^[[:space:]]*\[/ { inside = ($0 ~ /^[[:space:]]*\[profile\.mutants\][[:space:]]*$/) }
        inside && /^[[:space:]]*slow-timeout[[:space:]]*=/ { print; exit }
    ' "$config")
    [ -n "$line" ] || die "no slow-timeout in the mutants profile of $config"
    period=$(sed -n 's/.*period[[:space:]]*=[[:space:]]*"\([^"]*\)".*/\1/p' <<<"$line")
    after=$(sed -n 's/.*terminate-after[[:space:]]*=[[:space:]]*\([0-9][0-9]*\).*/\1/p' <<<"$line")
    if [ -z "$period" ] || [ -z "$after" ]; then
        die "the mutants slow-timeout in $config needs a period and terminate-after: $line"
    fi
    seconds=$(seconds_of "$period") || die "unknown duration $period in $config"
    awk -v s="$seconds" -v n="$after" 'BEGIN { print s * n }'
}

# "<seconds> <binary> <test>" for every test of the crates in a JUnit
# report that took longer than budget seconds, slowest first.
slow_tests() {
    local junit=$1 budget=$2
    shift 2
    awk -v budget="$budget" -v crates="$*" '
        function attr(tag, name,    m) {
            if (match(tag, " " name "=\"[^\"]*\"")) {
                m = substr(tag, RSTART + length(name) + 3, RLENGTH - length(name) - 4)
                return m
            }
            return ""
        }
        BEGIN {
            n = split(crates, list, " ")
            for (i = 1; i <= n; i++) pure[list[i]] = 1
            RS = "<testcase"
        }
        NR > 1 {
            tag = substr($0, 1, index($0, ">"))
            gsub(/[\n\t]/, " ", tag)
            binary = attr(tag, "classname")
            crate = binary
            sub(/::.*/, "", crate)
            time = attr(tag, "time")
            if ((crate in pure) && time + 0 > budget + 0) print time, binary, attr(tag, "name")
        }
    ' "$junit" | sort -k1,1gr
}

main() {
    [ $# -eq 1 ] || die "usage: ci/slow-tests.sh <junit.xml>"
    local junit=$1 crates limit budget slow
    [ -f "$junit" ] || die "no JUnit report at $junit"
    read -ra crates <<<"$(sed -n 's/^crates=(\(.*\))$/\1/p' "$root/docker/mutants.sh")"
    [ ${#crates[@]} -gt 0 ] || die "no crates=(...) line in docker/mutants.sh"
    limit=$(mutants_limit "$root/.config/nextest.toml")
    budget=$(awk -v l="$limit" 'BEGIN { print l / 2 }')
    slow=$(slow_tests "$junit" "$budget" "${crates[@]}")
    if [ -n "$slow" ]; then
        echo "tests of pure crates over $budget s, half the $limit s a mutation run gives a test:" >&2
        awk '{ printf "  %s s  %s %s\n", $1, $2, $3 }' <<<"$slow" >&2
        exit 1
    fi
    echo "no test of a pure crate over $budget s"
}

if [[ "${BASH_SOURCE[0]}" == "$0" ]]; then
    main "$@"
fi
