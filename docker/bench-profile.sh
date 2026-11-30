#!/usr/bin/env bash
# glyph-bench's divan benches recorded with perf, run by `make
# bench-profile` in the bench-profile compose service and by the Profile
# workflow. Per bench into profile/: collapsed stacks (.folded) and a
# flamegraph (.svg), with --hot the functions with the most self time
# (.hot.md), with --timings divan's table from a run without perf
# (.divan.txt). compare sets two such directories against each other.
set -euo pipefail
shopt -s inherit_errexit

out=profile
bench_dir=crates/glyph-bench
hot_rows=15
hot_chars=160
no_perf_events=3
record=(-F 999 --all-user --call-graph dwarf --user-callchains)
event=()

usage() {
    cat <<'EOF'
usage: docker/bench-profile.sh [--hot] [--timings] [--keep-data] <bench> [filter] [-- perf args]
       docker/bench-profile.sh [--hot] [--timings] [--keep-data] --all [-- perf args]
       docker/bench-profile.sh compare <base-dir> <head-dir> [--out <dir>]
       docker/bench-profile.sh list

Exits 3 when perf cannot open perf events here.
EOF
}

die() {
    echo "bench-profile: $*" >&2
    exit 1
}

benches() {
    local name
    awk '
        /^\[\[bench\]\]/ { open = 1; next }
        open && /^name *= *"/ {
            sub(/^name *= *"/, "")
            sub(/".*/, "")
            print
            open = 0
        }
    ' "$bench_dir/Cargo.toml" | while read -r name; do
        if grep -q 'divan::main' "$bench_dir/benches/$name.rs" 2>/dev/null; then
            echo "$name"
        fi
    done
}

stem_of() {
    if [ -z "${2:-}" ]; then
        echo "$1"
    else
        echo "$1-$(tr -c 'A-Za-z0-9_\n-' '_' <<<"$2")"
    fi
}

# Picks the event perf can sample here: the default (cycles), or
# cpu-clock in a VM without hardware counters.
probe() {
    local data=$out/.probe.data err=$out/.probe.err
    if perf record "${record[@]}" -q -o "$data" -- true >/dev/null 2>"$err"; then
        event=()
    elif perf record "${record[@]}" -e cpu-clock -q -o "$data" -- true >/dev/null 2>>"$err"; then
        event=(-e cpu-clock)
        echo "no hardware counters for perf here; sampling cpu-clock"
    else
        echo "perf cannot open perf events here: $(awk '!/^Error:$/ && !/^ *$/ { print; exit }' "$err")" >&2
        rm -f "$data" "$err"
        exit "$no_perf_events"
    fi
    rm -f "$data" "$err"
}

executable_of() {
    grep -F '"reason":"compiler-artifact"' |
        grep -F '"kind":["bench"]' |
        grep -F "\"name\":\"$1\"" |
        sed -n 's/.*"executable":"\([^"]*\)".*/\1/p' |
        tail -n 1
}

build() {
    local bench=$1 exe
    echo "\$ cargo bench -p glyph-bench --bench $bench --no-run" >&2
    # rust-lld packs code and read-only data into shared pages, which
    # perf's libdw unwinder rejects as overlapping maps (no stacks).
    exe=$(CARGO_PROFILE_BENCH_DEBUG=line-tables-only RUSTFLAGS=-Clink-arg=-Wl,-z,separate-code \
        cargo bench --locked -p glyph-bench --bench "$bench" --no-run \
        --message-format=json-render-diagnostics | executable_of "$bench")
    [ -n "$exe" ] || die "cargo built no executable for bench $bench"
    echo "$exe"
}

# The functions with the most self time (the weight of the stacks where
# they are the innermost frame) in collapsed stacks, as Markdown.
hot_table() {
    local stem=$1 folded=$2 rows=${3:-$hot_rows} total
    total=$(awk '$NF ~ /^[0-9]+$/ { t += $NF } END { printf "%d", t }' "$folded")
    printf '### %s: hot functions by self time\n\n| Share | Self | Function |\n|---|---|---|\n' "$stem"
    [ "$total" -gt 0 ] || return 0
    awk '
        $NF ~ /^[0-9]+$/ {
            n = $NF
            stack = $0
            sub(/ [0-9]+$/, "", stack)
            k = split(stack, frames, ";")
            self[frames[k]] += n
        }
        END { for (f in self) printf "%d\t%s\n", self[f], f }
    ' "$folded" |
        LC_ALL=C sort -t "$(printf '\t')" -k1,1nr -k2,2 |
        awk -F '\t' -v total="$total" -v chars="$hot_chars" -v rows="$rows" '
            NR <= rows && $1 > 0 {
                f = $2
                gsub(/\|/, "\\|", f)
                gsub(/`/, "'"'"'", f)
                if (length(f) > chars) f = substr(f, 1, chars) "…"
                printf "| %.1f%% | %d | `%s` |\n", $1 / total * 100, $1, f
            }
        '
}

# Median per benchmark, `group/case`, in nanoseconds, from divan's
# table: "<name>\t<ns>" per row. The box-drawing characters and µ are
# made single bytes first, so byte columns line up with the header's.
divan_medians() {
    sed -e 's/│/|/g' -e 's/[├╰]/+/g' -e 's/─/-/g' -e 's/µ/u/g' "$1" | awk '
        function ns(text,    parts, n, scale) {
            n = split(text, parts, " ")
            if (n != 2 || parts[1] !~ /^[0-9.]+$/) return -1
            if (parts[2] == "ps") scale = 0.001
            else if (parts[2] == "ns") scale = 1
            else if (parts[2] == "us") scale = 1000
            else if (parts[2] == "ms") scale = 1000000
            else if (parts[2] == "s") scale = 1000000000
            else return -1
            return parts[1] * scale
        }
        !header {
            if ($0 ~ /fastest/ && $0 ~ /median/) {
                header = 1
                rest = $0
                for (i = 1; i <= 3; i++) {
                    at = index(rest, "|")
                    if (at == 0) { header = 0; break }
                    bar[i] = (i == 1 ? 0 : bar[i - 1]) + at
                    rest = substr(rest, at + 1)
                }
            }
            next
        }
        length($0) > bar[3] {
            cell = substr($0, 1, bar[1] - 1)
            median = substr($0, bar[2] + 1, bar[3] - bar[2] - 1)
            gsub(/^ +| +$/, "", median)
            match(cell, /[^|+ -]/)
            if (RSTART <= 1) next
            name = substr(cell, RSTART)
            sub(/  .*/, "", name)
            sub(/ +$/, "", name)
            if (name == "" || median ~ /\/s$/) next
            depth = int((RSTART - 1) / 3)
            if (depth < 1) depth = 1
            path[depth] = name
            full = path[1]
            for (i = 2; i <= depth; i++) full = full "/" path[i]
            value = ns(median)
            if (value >= 0) printf "%s\t%.6f\n", full, value
        }
    '
}

# Base against head medians ("<name>\t<ns>" files) as a Markdown table.
timing_table() {
    local stem=$1 base=$2 head=$3
    printf '\n### %s: divan median\n\n| Benchmark | Base | Head | Change |\n|---|---|---|---|\n' "$stem"
    awk -F '\t' '
        function show(v) {
            if (v >= 1e9) return sprintf("%.3f s", v / 1e9)
            if (v >= 1e6) return sprintf("%.3f ms", v / 1e6)
            if (v >= 1e3) return sprintf("%.3f µs", v / 1e3)
            return sprintf("%.3f ns", v)
        }
        NR == FNR { base[$1] = $2; next }
        {
            if (($1 in base) && base[$1] > 0) {
                before = show(base[$1])
                change = sprintf("%+.1f%%", ($2 - base[$1]) / base[$1] * 100)
            } else {
                before = "–"
                change = "–"
            }
            printf "| `%s` | %s | %s | %s |\n", $1, before, show($2), change
        }
    ' "$base" "$head"
}

profile_one() {
    local bench=$1 filter=$2 stem exe data folded
    stem=$(stem_of "$bench" "$filter")
    exe=$(build "$bench")
    local args=(--bench --color never)
    [ -z "$filter" ] || args+=("$filter")
    if [ "$timings" = true ]; then
        echo "\$ $exe ${args[*]}"
        "$exe" "${args[@]}" | tee "$out/$stem.divan.txt"
    fi
    data=$out/$stem.data
    folded=$out/$stem.folded
    echo "\$ perf record ${record[*]} ${event[*]} ${perf_args[*]} -o $data -- $exe --bench --min-time 1 $filter"
    perf record "${record[@]}" "${event[@]}" "${perf_args[@]}" -o "$data" -- \
        "$exe" --bench --min-time 1 ${filter:+"$filter"} >/dev/null
    perf script -i "$data" 2>/dev/null | rustfilt | inferno-collapse-perf >"$folded"
    inferno-flamegraph --title "$stem" <"$folded" >"$out/$stem.svg"
    echo "$out/$stem.svg"
    [ "$keep_data" = true ] || rm -f "$data" "$data.old"
    if [ "$hot" = true ]; then
        hot_table "$stem" "$folded" | tee "$out/$stem.hot.md"
    fi
}

cmd_record() {
    hot=false
    timings=false
    keep_data=false
    perf_args=()
    local all=false positional=()
    while [ $# -gt 0 ]; do
        case $1 in
            --) shift; perf_args=("$@"); break ;;
            --all) all=true ;;
            --hot) hot=true ;;
            --timings) timings=true ;;
            --keep-data) keep_data=true ;;
            -*) die "unknown flag $1" ;;
            *) positional+=("$1") ;;
        esac
        shift
    done
    local known
    known=$(benches)
    if [ "$all" = true ]; then
        [ ${#positional[@]} -eq 0 ] || die "--all profiles every bench; unexpected ${positional[0]}"
    else
        if [ ${#positional[@]} -lt 1 ] || [ ${#positional[@]} -gt 2 ]; then
            usage >&2
            exit 2
        fi
        grep -qx -e "${positional[0]}" <<<"$known" ||
            die "unknown bench ${positional[0]}; divan benches: $(tr '\n' ' ' <<<"$known")"
    fi
    mkdir -p "$out"
    probe
    if [ "$all" = true ]; then
        local bench
        for bench in $known; do
            profile_one "$bench" ""
        done
    else
        profile_one "${positional[0]}" "${positional[1]:-}"
    fi
}

stems() {
    local file
    for file in "$1"/*"$2"; do
        [ -e "$file" ] || continue
        file=${file##*/}
        echo "${file%"$2"}"
    done
}

cmd_compare() {
    local positional=() dest=$out/compare
    while [ $# -gt 0 ]; do
        case $1 in
            --out) dest=${2:?--out needs a directory}; shift ;;
            -*) die "unknown flag $1" ;;
            *) positional+=("$1") ;;
        esac
        shift
    done
    [ ${#positional[@]} -eq 2 ] || {
        usage >&2
        exit 2
    }
    local base=${positional[0]} head=${positional[1]} stem report work
    mkdir -p "$dest"
    work=$(mktemp -d)
    report=$dest/summary.md
    echo "## Benchmarks, base against head" >"$report"
    local timed=false
    for stem in $(stems "$head" .divan.txt); do
        divan_medians "$head/$stem.divan.txt" >"$work/head"
        if [ -f "$base/$stem.divan.txt" ]; then
            divan_medians "$base/$stem.divan.txt" >"$work/base"
        else
            : >"$work/base"
        fi
        timing_table "$stem" "$work/base" "$work/head" >>"$report"
        timed=true
    done
    [ "$timed" = true ] || printf '\nNo divan timings in head.\n' >>"$report"
    for stem in $(stems "$head" .folded); do
        [ -f "$base/$stem.folded" ] || continue
        inferno-diff-folded "$base/$stem.folded" "$head/$stem.folded" >"$dest/$stem.diff.folded"
        inferno-flamegraph --title "$stem: base to head" <"$dest/$stem.diff.folded" >"$dest/$stem.diff.svg"
        echo "$dest/$stem.diff.svg"
    done
    for stem in $(stems "$head" .hot.md); do
        echo >>"$report"
        cat "$head/$stem.hot.md" >>"$report"
    done
    rm -rf "$work"
    cat "$report"
}

main() {
    case "${1:-}" in
        compare) shift; cmd_compare "$@" ;;
        list) benches ;;
        -h | --help | help) usage ;;
        '') usage >&2; exit 2 ;;
        *) cmd_record "$@" ;;
    esac
}

if [[ "${BASH_SOURCE[0]}" == "$0" ]]; then
    main "$@"
fi
