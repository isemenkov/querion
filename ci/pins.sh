#!/usr/bin/env bash
# The GitHub Actions the workflows use and the tools ci/hetzner.sh
# downloads, each pin against the newest release tag of its repository.
# Run by `make deps-check`; reports, changes nothing.
set -euo pipefail
shopt -s inherit_errexit

root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)

# "<name> <repository URL>" per `uses: owner/repo[/path]@tag`.
workflow_pins() {
    sed -n 's/^[[:space:]]*\(-[[:space:]]*\)\{0,1\}uses:[[:space:]]*\([^[:space:]#]*\).*/\2/p' "$1" |
        grep -v -e '^\./' -e '^docker://' |
        while IFS=@ read -r name tag; do
            [ -n "$tag" ] || continue
            echo "$name $tag https://github.com/$(cut -d/ -f1-2 <<<"$name")"
        done
}

# "<name> <tag> <repository URL>" per known `<NAME>_VERSION=` line.
script_pins() {
    awk '
        BEGIN {
            url["HCLOUD_VERSION"] = "https://github.com/hetznercloud/cli"
            name["HCLOUD_VERSION"] = "hcloud"
            url["RUNNER_VERSION"] = "https://github.com/actions/runner"
            name["RUNNER_VERSION"] = "actions-runner"
        }
        /^[A-Z_]+_VERSION=/ {
            split($0, kv, "=")
            value = kv[2]
            gsub(/"/, "", value)
            if (kv[1] in url) print name[kv[1]], value, url[kv[1]]
        }
    ' "$1"
}

# The newest release tag (vX, vX.Y or vX.Y.Z, no pre-release) of tag
# names on stdin.
newest_tag() {
    { grep -E '^v?[0-9]+(\.[0-9]+)*$' || true; } | sort -V | tail -n 1
}

# "current", or "<newest> available"; a major-only pin (v7) is current
# while the newest tag has the same major.
pin_status() {
    local pin=$1 newest=$2
    if [ -z "$newest" ]; then
        echo "no release tags"
        return
    fi
    local want=$newest
    if [[ $pin =~ ^v?[0-9]+$ ]]; then
        want=${newest%%.*}
    fi
    if [ "${pin#v}" = "${want#v}" ] ||
        [ "$(printf '%s\n%s\n' "${pin#v}" "${want#v}" | sort -V | tail -n 1)" = "${pin#v}" ]; then
        echo current
    else
        echo "$newest available"
    fi
}

# One "<name> <tag> <url> <file,file>" line per pin from "<name> <tag>
# <url> <file>" lines.
group() {
    awk 'NF == 4 && !(($0) in done) {
            done[$0] = 1
            key = $1 " " $2 " " $3
            if (!(key in files)) keys[++n] = key
            files[key] = (key in files) ? files[key] "," $4 : $4
        }
        END { for (i = 1; i <= n; i++) print keys[i], files[keys[i]] }' | sort
}

remote_tags() {
    git ls-remote --tags --refs "$1" | sed 's|.*refs/tags/||'
}

main() {
    local file name tag url newest status pins=""
    for file in "$root"/.github/workflows/*.yml; do
        pins+=$(workflow_pins "$file" | sed "s|\$| ${file##*/}|")$'\n'
    done
    pins+=$(script_pins "$root/ci/hetzner.sh" | sed 's|$| ci/hetzner.sh|')$'\n'
    echo "pinned tools of the workflows and ci/hetzner.sh:"
    group <<<"$pins" | while read -r name tag url file; do
        if newest=$(remote_tags "$url" | newest_tag); then
            status=$(pin_status "$tag" "$newest")
        else
            status="tags not readable"
        fi
        printf '  %-28s %-9s %-22s %s\n' "$name" "$tag" "$status" "$file"
    done
}

if [[ "${BASH_SOURCE[0]}" == "$0" ]]; then
    main "$@"
fi
