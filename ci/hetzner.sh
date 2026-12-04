#!/usr/bin/env bash
# Hetzner Cloud servers for one workflow run each, running one
# just-in-time GitHub runner, used by the Mutants and Profile workflows;
# the reaper deletes those left past their deadline.
set -Eeuo pipefail

HCLOUD_VERSION=v1.71.0
RUNNER_VERSION=v2.338.2

LABEL=querion-ci
RUNNER_UID=1001
# Hetzner mails a root password for a server created without an SSH key.
# Nobody holds the private half of this one, and the firewall drops all
# inbound traffic anyway.
SSH_PUBLIC_KEY="ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIKW8YGqIO6o1bUShBiOWKMn52N9tQztyt4Yow5uN0we9 querion-ci-no-private-key"

usage() {
    cat <<'EOF'
usage: ci/hetzner.sh <command>

  install                     download the pinned hcloud CLI into ~/.local/bin
  ci-passed <sha> [minutes]   exit 0 when the newest CI run of the commit
                              succeeded; wait while it is queued or running,
                              up to <minutes> (default 45), polling every
                              POLL seconds (default 30); fail otherwise
  types <kind> [min-cores]    list matching server types and locations,
                              best first, with the ones over MAX_PRICE
  up <name> <kind|type> [<hours>] [--perf]
                              create a server running one just-in-time
                              GitHub runner labelled <name>, wait until it
                              is online
  cost <name> <hourly>        print the billed hours and net EUR of the
                              server so far
  down <name>                 delete the server and its runner registration
  reap [--dry-run]            delete querion-ci servers past their deadline

kind: mutants (lowest price per vCPU-hour, at least 1 GiB per vCPU, 8 or
more vCPUs) or profile (dedicated vCPUs, 4 of them, cheapest); any other
value is a server type name.

MAX_PRICE caps the net EUR per hour of the server (default: 0.05 for
mutants, 0.15 for profile, none for a named type). When every type and
location under it is sold out, up waits a minute and tries again, 5
times, then fails without creating anything.

MAX_COST caps the net EUR of one run: each type may live
floor(MAX_COST / its hourly price) started hours, at most 24, and a type
that cannot afford one hour is skipped; <hours> is then not needed.
Without MAX_COST the server lives <hours> started hours. up outputs the
hours and job-minutes (hours * 60 - 10) for the job timeout.

ci-passed reads GH_TOKEN (Actions: read) and GITHUB_REPOSITORY; up and
down read HCLOUD_TOKEN, GH_TOKEN (Administration: write on the
repository) and GITHUB_REPOSITORY.
EOF
}

die() {
    echo "hetzner: $*" >&2
    exit 1
}

need() {
    for tool in "$@"; do
        command -v "$tool" >/dev/null || die "$tool not found"
    done
}

need_env() {
    for var in "$@"; do
        [ -n "${!var:-}" ] || die "$var is not set"
    done
}

output() {
    echo "$1=$2"
    if [ -n "${GITHUB_OUTPUT:-}" ]; then
        echo "$1=$2" >>"$GITHUB_OUTPUT"
    fi
}

cmd_install() {
    need curl sha256sum tar
    local dir="$HOME/.local/bin" tmp
    tmp=$(mktemp -d)
    local base="https://github.com/hetznercloud/cli/releases/download/$HCLOUD_VERSION"
    curl -fsSL -o "$tmp/hcloud-linux-amd64.tar.gz" "$base/hcloud-linux-amd64.tar.gz"
    curl -fsSL -o "$tmp/checksums.txt" "$base/checksums.txt"
    (cd "$tmp" && grep ' hcloud-linux-amd64.tar.gz$' checksums.txt | sha256sum -c --quiet -)
    mkdir -p "$dir"
    tar -xzf "$tmp/hcloud-linux-amd64.tar.gz" -C "$dir" hcloud
    rm -rf "$tmp"
    if [ -n "${GITHUB_PATH:-}" ]; then
        echo "$dir" >>"$GITHUB_PATH"
    fi
    "$dir/hcloud" version
}

default_max_price() {
    case $1 in
    mutants) echo 0.05 ;;
    profile) echo 0.15 ;;
    *) echo 1000 ;;
    esac
}

# Prints "<type> <location> <net EUR per hour> <vCPUs>" for every type of
# the kind in every location that orders it at or under max, best first;
# with "over", only the ones above max instead.
candidates() {
    local kind=$1 max=$2 which=${3:-within} min_cores=${4:-8}
    need hcloud jq
    hcloud server-type list -o json | rank "$kind" "$max" "$which" "$min_cores"
}

rank() {
    jq -r --arg kind "$1" --argjson max "$2" --arg which "$3" --argjson min "${4:-8}" '
        map(select(.architecture == "x86"
            and ((.deprecated // false) | not)
            and (.deprecation == null)))
        | (if $kind == "mutants" then
            map(select(.memory >= .cores and .cores >= $min))
        elif $kind == "profile" then
            map(select(.cpu_type == "dedicated" and .cores == 4))
        else
            map(select(.name == $kind))
        end)
        | [.[] as $t
            | ([$t.locations // [] | .[] | select(.deprecation == null) | .name]) as $orderable
            | $t.prices[]
            | select(($t.locations == null) or (.location as $l | $orderable | any(. == $l)))
            | {
                name: $t.name,
                location: .location,
                cores: $t.cores,
                hourly: ((.price_hourly.net | tonumber) + 0)
            }]
        | map(select(if $which == "over" then .hourly > $max else .hourly <= $max end))
        | (if $kind == "mutants" then sort_by(.hourly / .cores, -.cores, .hourly) else sort_by(.hourly) end)
        | .[] | "\(.name) \(.location) \(.hourly) \(.cores)"'
}

cmd_types() {
    [ $# -ge 1 ] || die "types needs a kind"
    need_env HCLOUD_TOKEN
    local kind=$1 min_cores=${2:-8} max
    max=${MAX_PRICE:-$(default_max_price "$kind")}
    echo "at most $max EUR/h net:"
    candidates "$kind" "$max" within "$min_cores"
    echo "over $max EUR/h net:"
    candidates "$kind" "$max" over "$min_cores"
}

ensure_resources() {
    hcloud firewall describe "$LABEL" >/dev/null 2>&1 ||
        hcloud firewall create --name "$LABEL" --label "$LABEL=true" >/dev/null ||
        hcloud firewall describe "$LABEL" >/dev/null
    hcloud ssh-key describe "$LABEL" >/dev/null 2>&1 ||
        hcloud ssh-key create --name "$LABEL" --label "$LABEL=true" --public-key "$SSH_PUBLIC_KEY" >/dev/null ||
        hcloud ssh-key describe "$LABEL" >/dev/null
}

user_data() {
    local jit=$1 perf=$2 version=${RUNNER_VERSION#v}
    cat <<EOF
#!/bin/bash
set -Eeuo pipefail
export DEBIAN_FRONTEND=noninteractive
apt-get update
apt-get install -y --no-install-recommends make git
if [ "$perf" = 1 ]; then
    sysctl -w kernel.perf_event_paranoid=1
fi
useradd -m -u $RUNNER_UID -s /bin/bash -G docker runner
install -d -o runner -g runner /home/runner/actions-runner
cd /home/runner/actions-runner
curl -fsSL "https://github.com/actions/runner/releases/download/$RUNNER_VERSION/actions-runner-linux-x64-$version.tar.gz" | tar -xz
./bin/installdependencies.sh
chown -R runner:runner /home/runner/actions-runner
sudo -u runner -H ./run.sh --jitconfig '$jit'
EOF
}

runner_ids() {
    gh api --paginate "repos/$GITHUB_REPOSITORY/actions/runners" \
        --jq ".runners[] | select(.name == \"$1\") | .id"
}

delete_runner() {
    local id
    for id in $(runner_ids "$1"); do
        gh api -X DELETE "repos/$GITHUB_REPOSITORY/actions/runners/$id" >/dev/null || true
    done
}

delete_server() {
    if hcloud server describe "$1" >/dev/null 2>&1; then
        hcloud server delete "$1"
    fi
}

# Appends the started hours each candidate may live: <hours> as given,
# or what MAX_COST affords at its price (at most 24), dropping the ones
# that cannot afford one.
with_hours() {
    awk -v fixed="$1" -v budget="${MAX_COST:-}" '{
        if (budget == "") h = fixed
        else { h = int(budget / $3 + 1e-9); if (h > 24) h = 24 }
        if (h >= 1) print $0, h
    }'
}

cmd_up() {
    [ $# -ge 2 ] || die "up needs a name and a kind or type"
    local name=$1 kind=$2 hours="" perf=0 arg
    shift 2
    for arg in "$@"; do
        case $arg in
        --perf) perf=1 ;;
        *) hours=$arg ;;
        esac
    done
    if [ -n "${MAX_COST:-}" ]; then
        [[ $MAX_COST =~ ^[0-9]+(\.[0-9]+)?$ ]] || die "MAX_COST must be a number of EUR, not $MAX_COST"
    else
        [[ $hours =~ ^[1-9][0-9]*$ ]] || die "hours must be a positive whole number, not ${hours:-none}"
    fi
    need_env HCLOUD_TOKEN GH_TOKEN GITHUB_REPOSITORY
    need hcloud gh jq

    local max list over
    max=${MAX_PRICE:-$(default_max_price "$kind")}
    [[ $max =~ ^[0-9]+(\.[0-9]+)?$ ]] || die "MAX_PRICE must be a number of EUR per hour, not $max"
    list=$(candidates "$kind" "$max")
    over=$(candidates "$kind" "$max" over | awk '{ printf " %s/%s %s", $1, $2, $3 }')
    [ -n "$list" ] || die "no x86 server type of $kind orders at $max EUR/h net or less; over it:$over"
    list=$(with_hours "$hours" <<<"$list")
    [ -n "$list" ] || die "no x86 server type of $kind at $max EUR/h net or less runs one hour for $MAX_COST EUR"
    echo "at most $max EUR/h net, best first, with the hours each may run:"
    echo "$list"
    ensure_resources

    local jit runner_id encoded
    jit=$(gh api -X POST "repos/$GITHUB_REPOSITORY/actions/runners/generate-jitconfig" \
        -f name="$name" -F runner_group_id=1 -f 'labels[]=self-hosted' -f "labels[]=$name" \
        -f work_folder=_work)
    runner_id=$(jq -r .runner.id <<<"$jit")
    encoded=$(jq -r .encoded_jit_config <<<"$jit")
    trap 'delete_server "$name"; delete_runner "$name"' ERR INT TERM

    local data deadline
    data=$(mktemp)
    chmod 600 "$data"
    user_data "$encoded" "$perf" >"$data"

    local created="" type location hourly cores round
    for round in 1 2 3 4 5; do
        while read -r type location hourly cores hours; do
            deadline=$(($(date +%s) + hours * 3600 + 900))
            echo "creating $name: $type in $location, $hourly EUR/h net, $cores vCPUs, up to $hours h"
            if hcloud server create --name "$name" --type "$type" --image docker-ce \
                --location "$location" --ssh-key "$LABEL" --firewall "$LABEL" \
                --label "$LABEL=true" --label "run=${GITHUB_RUN_ID:-local}" --label "deadline=$deadline" \
                --user-data-from-file "$data" >/dev/null; then
                created=1
                break
            fi
            delete_server "$name"
        done <<<"$list"
        [ -n "$created" ] && break
        if [ "$round" -lt 5 ]; then
            echo "nothing at $max EUR/h net or less is available; trying again in a minute"
            sleep 60
        fi
    done
    rm -f "$data"
    if [ -z "$created" ]; then
        delete_runner "$name"
        die "no server type at $max EUR/h net or less could be created in 5 tries; over it:$over"
    fi
    output server-type "$type"
    output location "$location"
    output price-hourly "$hourly"
    output hours "$hours"
    output job-minutes "$((hours * 60 - 10))"
    output runner-id "$runner_id"

    local status=""
    for _ in $(seq 60); do
        status=$(gh api "repos/$GITHUB_REPOSITORY/actions/runners/$runner_id" --jq .status 2>/dev/null || true)
        [ "$status" = online ] && break
        sleep 10
    done
    if [ "$status" != online ]; then
        delete_server "$name"
        delete_runner "$name"
        die "runner $name did not come online within 10 minutes"
    fi
    trap - ERR INT TERM
    echo "runner $name online"
}

# Prints "<status> <conclusion or -> <url>" of the newest CI run of the
# commit, nothing when it has none.
ci_run() {
    gh run list -R "$GITHUB_REPOSITORY" --workflow CI --commit "$1" --limit 1 \
        --json status,conclusion,url \
        --jq '.[0] // empty | "\(.status) \(if (.conclusion // "") == "" then "-" else .conclusion end) \(.url)"'
}

cmd_ci_passed() {
    [ $# -ge 1 ] || die "ci-passed needs a commit"
    local sha=$1 minutes=${2:-45} poll=${POLL:-30} run status conclusion url deadline
    [[ $minutes =~ ^[0-9]+$ ]] || die "minutes must be a whole number, not $minutes"
    need_env GH_TOKEN GITHUB_REPOSITORY
    need gh
    deadline=$((SECONDS + minutes * 60))
    while :; do
        if run=$(ci_run "$sha"); then
            [ -n "$run" ] || die "no CI run on $sha: push it to master or run CI on it first"
            read -r status conclusion url <<<"$run"
            if [ "$status" = completed ]; then
                [ "$conclusion" = success ] || die "CI on $sha ended $conclusion: $url"
                echo "CI passed on $sha: $url"
                return 0
            fi
            echo "CI on $sha is $status: $url"
        else
            echo "could not read the CI runs of $sha; trying again"
        fi
        [ "$SECONDS" -lt "$deadline" ] || die "CI on $sha did not finish within $minutes minutes"
        sleep "$poll"
    done
}

# Hetzner bills each started hour, at least one.
billed() {
    awk -v seconds="$1" -v hourly="$2" 'BEGIN {
        h = int((seconds + 3599) / 3600); if (h < 1) h = 1
        printf "Server cost: %d h × %s EUR/h = %.4f EUR net\n", h, hourly, h * hourly
    }'
}

cmd_cost() {
    [ $# -eq 2 ] || die "cost needs the name and the hourly price"
    local name=$1 hourly=$2 created
    [[ $hourly =~ ^[0-9]+(\.[0-9]+)?$ ]] || die "the hourly price must be a number of EUR, not $hourly"
    need_env HCLOUD_TOKEN
    need hcloud jq
    created=$(hcloud server describe "$name" -o json 2>/dev/null | jq -r .created) ||
        die "no server $name"
    created=$(date -d "$created" +%s)
    billed "$(($(date +%s) - created))" "$hourly"
}

cmd_down() {
    [ $# -eq 1 ] || die "down needs the name"
    need_env HCLOUD_TOKEN GH_TOKEN GITHUB_REPOSITORY
    need hcloud gh
    delete_server "$1"
    delete_runner "$1"
}

cmd_reap() {
    local dry=0
    [ "${1:-}" = --dry-run ] && dry=1
    need_env HCLOUD_TOKEN
    need hcloud jq
    local now name deadline
    now=$(date +%s)
    hcloud server list -l "$LABEL" -o json |
        jq -r '.[] | "\(.name) \(.labels.deadline // 0)"' |
        while read -r name deadline; do
            [[ $deadline =~ ^[0-9]+$ ]] || deadline=0
            if [ "$deadline" -lt "$now" ]; then
                if [ "$dry" = 1 ]; then
                    echo "would delete $name (deadline $deadline)"
                else
                    echo "deleting $name (deadline $deadline)"
                    hcloud server delete "$name"
                fi
            fi
        done
}

main() {
    [ $# -ge 1 ] || {
        usage
        exit 1
    }
    local command=$1
    shift
    case $command in
    install) cmd_install "$@" ;;
    ci-passed) cmd_ci_passed "$@" ;;
    types) cmd_types "$@" ;;
    up) cmd_up "$@" ;;
    cost) cmd_cost "$@" ;;
    down) cmd_down "$@" ;;
    reap) cmd_reap "$@" ;;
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
