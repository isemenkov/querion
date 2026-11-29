#!/usr/bin/env bash
# Mutation run records: whether a run is due by the `Last run:` line of
# docs/architecture/testing.md and the history since its commit, which
# pure crates changed since a revision, and a Markdown summary of
# mutants.out/. The pure crates are the list in docker/mutants.sh.
set -euo pipefail
shopt -s inherit_errexit

root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
repo=$root
testing_md=$root/docs/architecture/testing.md
due_days=14
not_due=2

read -ra crates <<<"$(sed -n 's/^crates=(\(.*\))$/\1/p' "$root/docker/mutants.sh")"
[ ${#crates[@]} -gt 0 ] || {
    echo "mutants-due: no crates=(...) line in docker/mutants.sh" >&2
    exit 1
}

usage() {
    cat <<'EOF'
usage: ci/mutants-due.sh <command>

  due                  exit 0 when a mutation run is due, 2 when not: the
                       last run is 14 or more days old and a pure crate
                       changed since its commit
  changed <rev|last>   the pure crates changed since rev, one per line;
                       last: the last run's commit, every pure crate when
                       it is not recorded
  summary [dir]        missed, timed out, caught and unviable mutants per
                       crate from dir (mutants.out), as Markdown
EOF
}

die() {
    echo "mutants-due: $*" >&2
    exit 1
}

join() {
    local IFS=,
    local text="$*"
    echo "${text//,/, }"
}

# Prints "<date> <commit>" of the first `Last run:` line, `-` for a
# commit that is not recorded.
last_run() {
    awk '
        /^[[:space:]]*Last run: / {
            sub(/^[[:space:]]*Last run: /, "")
            commit = "-"
            if (NF >= 2 && $2 ~ /^\([0-9a-fA-F]+\)$/) {
                commit = substr($2, 2, length($2) - 2)
            }
            print $1, commit
            found = 1
            exit
        }
        END { if (!found) exit 1 }
    ' "$1"
}

days_of() {
    [[ $1 =~ ^[0-9]{4}-[0-9]{2}-[0-9]{2}$ ]] || return 1
    local secs
    secs=$(date -u -d "$1" +%s 2>/dev/null) || return 1
    echo $((secs / 86400))
}

today() {
    date -u +%F
}

crates_of_paths() {
    local paths krate
    paths=$(cat)
    for krate in "${crates[@]}"; do
        if grep -q -e "^crates/$krate/" <<<"$paths"; then
            echo "$krate"
        fi
    done
}

changed_paths() {
    git -C "$repo" log --format= --name-only "$1..HEAD" --
}

# Prints the reason; returns 0 when due.
decide() {
    local age=$1 commit=$2
    shift 2
    if [ "$age" -lt "$due_days" ]; then
        echo "not due: the last run is $age days old, under $due_days"
        return 1
    elif [ $# -eq 0 ]; then
        echo "not due: no pure crate changed since the last run"
        return 1
    elif [ "$commit" = - ]; then
        echo "due: the last run is $age days old and its commit is not recorded, so every pure crate counts as changed"
    else
        echo "due: the last run is $age days old and $(join "$@") changed since"
    fi
}

record() {
    last_run "$testing_md" ||
        die "$testing_md has no \`Last run: YYYY-MM-DD (<commit>)\` line"
}

cmd_due() {
    local fields date commit ran now age list
    local changed=()
    fields=$(record)
    read -r date commit <<<"$fields"
    ran=$(days_of "$date") || die "\`$date\` in $testing_md is not a date"
    now=$(days_of "$(today)")
    age=$((now - ran))
    if [ "$commit" = - ]; then
        changed=("${crates[@]}")
        echo "last run: $date, commit not recorded ($age days ago)"
    else
        list=$(changed_paths "$commit" | crates_of_paths)
        [ -z "$list" ] || mapfile -t changed <<<"$list"
        echo "last run: $date at $commit ($age days ago)"
    fi
    if [ ${#changed[@]} -eq 0 ]; then
        echo "changed crates: none"
    else
        echo "changed crates: $(join "${changed[@]}")"
    fi
    decide "$age" "$commit" "${changed[@]}" || exit "$not_due"
}

cmd_changed() {
    [ $# -eq 1 ] || die "changed needs a revision, or last"
    local rev=$1 what fields date commit list
    if [ "$rev" = last ]; then
        fields=$(record)
        read -r date commit <<<"$fields"
        if [ "$commit" = - ]; then
            echo "the last run ($date) has no commit recorded: every pure crate counts as changed" >&2
            printf '%s\n' "${crates[@]}"
            return
        fi
        rev=$commit
        what="the last run ($commit)"
    else
        what=$rev
    fi
    list=$(changed_paths "$rev" | crates_of_paths)
    if [ -z "$list" ]; then
        echo "no pure crate changed since $what" >&2
        return
    fi
    local names
    mapfile -t names <<<"$list"
    echo "changed since $what: $(join "${names[@]}")" >&2
    echo "$list"
}

summary() {
    local dir=${1:-mutants.out} kind
    local files=()
    for kind in missed timeout caught unviable; do
        [ ! -f "$dir/$kind.txt" ] || files+=("$dir/$kind.txt")
    done
    echo "## Mutants"
    echo
    if [ ${#files[@]} -eq 0 ]; then
        echo "No mutants were tested."
        return
    fi
    awk '
        FNR == 1 {
            kind = FILENAME
            sub(/.*\//, "", kind)
            sub(/\.txt$/, "", kind)
        }
        {
            line = $0
            gsub(/^[ \t]+|[ \t]+$/, "", line)
            if (line == "") next
            k = "other"
            if (line ~ /^crates\//) {
                k = line
                sub(/^crates\//, "", k)
                sub(/\/.*/, "", k)
            }
            if (!(k in seen)) {
                seen[k] = 1
                names[++n] = k
            }
            count[k, kind]++
            if (kind == "missed") missed[k] = missed[k] "- `" line "`\n"
        }
        END {
            if (n == 0) {
                print "No mutants were tested."
                exit
            }
            for (i = 2; i <= n; i++) {
                v = names[i]
                for (j = i - 1; j >= 1 && names[j] > v; j--) names[j + 1] = names[j]
                names[j + 1] = v
            }
            print "| Crate | Missed | Timed out | Caught | Unviable |"
            print "|---|---|---|---|---|"
            for (i = 1; i <= n; i++) {
                k = names[i]
                printf "| %s | %d | %d | %d | %d |\n", k, count[k, "missed"], count[k, "timeout"], count[k, "caught"], count[k, "unviable"]
            }
            for (i = 1; i <= n; i++) {
                k = names[i]
                if (k in missed) printf "\n### Missed in %s\n\n%s", k, missed[k]
            }
        }
    ' "${files[@]}"
}

main() {
    [ $# -ge 1 ] || {
        usage >&2
        exit 1
    }
    local name=$1
    shift
    case $name in
        due) cmd_due "$@" ;;
        changed) cmd_changed "$@" ;;
        summary) summary "$@" ;;
        -h | --help | help) usage ;;
        *)
            usage >&2
            exit 1
            ;;
    esac
}

if [[ "${BASH_SOURCE[0]}" == "$0" ]]; then
    main "$@"
fi
