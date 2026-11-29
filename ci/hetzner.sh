#!/usr/bin/env bash
# Hetzner Cloud servers for one workflow run each, running one
# just-in-time GitHub runner, used by the Mutants and Profile workflows;
# the reaper deletes those left past their deadline.
set -Eeuo pipefail

HCLOUD_VERSION=v1.71.0
RUNNER_VERSION=v2.338.2

LABEL=glyph-ci
RUNNER_UID=1001
# Hetzner mails a root password for a server created without an SSH key.
# Nobody holds the private half of this one, and the firewall drops all
# inbound traffic anyway.
SSH_PUBLIC_KEY="ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIKW8YGqIO6o1bUShBiOWKMn52N9tQztyt4Yow5uN0we9 glyph-ci-no-private-key"

usage() {
    cat <<'EOF'
usage: ci/hetzner.sh <command>

  install                     download the pinned hcloud CLI into ~/.local/bin
  types <kind> [min-cores]    list matching server types, cheapest first
  up <name> <kind|type> <hours> [--perf]
                              create a server running one just-in-time
                              GitHub runner labelled <name>, wait until it
                              is online
  down <name>                 delete the server and its runner registration
  reap [--dry-run]            delete glyph-ci servers past their deadline

kind: mutants (lowest price per vCPU-hour, at least 1 GiB per vCPU, 8 or
more vCPUs) or profile (dedicated vCPUs, 4 of them, cheapest); any other
value is a server type name.

up and down read HCLOUD_TOKEN, GH_TOKEN (Administration: write on the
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

# Prints "<type> <location> <net price per hour> <vCPUs>" per orderable
# combination, best first.
candidates() {
    local kind=$1 min_cores=${2:-8}
    need hcloud jq
    hcloud server-type list -o json | jq -r --arg kind "$kind" --argjson min "$min_cores" '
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
        | [.[] as $t | $t.prices[] | {
            name: $t.name,
            location: .location,
            cores: $t.cores,
            hourly: (.price_hourly.net | tonumber)
        }]
        | (if $kind == "mutants" then sort_by(.hourly / .cores, -.cores) else sort_by(.hourly) end)
        | .[] | "\(.name) \(.location) \(.hourly) \(.cores)"'
}

cmd_types() {
    [ $# -ge 1 ] || die "types needs a kind"
    need_env HCLOUD_TOKEN
    candidates "$@"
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

cmd_up() {
    [ $# -ge 3 ] || die "up needs a name, a kind or type, and hours"
    local name=$1 kind=$2 hours=$3 perf=0
    [ "${4:-}" = --perf ] && perf=1
    [[ $hours =~ ^[1-9][0-9]*$ ]] || die "hours must be a positive whole number, not $hours"
    need_env HCLOUD_TOKEN GH_TOKEN GITHUB_REPOSITORY
    need hcloud gh jq

    local list
    list=$(candidates "$kind")
    [ -n "$list" ] || die "no x86 server type matches $kind"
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
    deadline=$(($(date +%s) + hours * 3600 + 900))

    local created="" type location hourly cores
    while read -r type location hourly cores; do
        echo "creating $name: $type in $location, $hourly EUR/h net, $cores vCPUs"
        if hcloud server create --name "$name" --type "$type" --image docker-ce \
            --location "$location" --ssh-key "$LABEL" --firewall "$LABEL" \
            --label "$LABEL=true" --label "run=${GITHUB_RUN_ID:-local}" --label "deadline=$deadline" \
            --user-data-from-file "$data" >/dev/null; then
            created=1
            break
        fi
        delete_server "$name"
    done <<<"$list"
    rm -f "$data"
    if [ -z "$created" ]; then
        delete_runner "$name"
        die "no matching server type could be created in any location"
    fi
    output server-type "$type"
    output location "$location"
    output price-hourly "$hourly"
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

[ $# -ge 1 ] || {
    usage
    exit 1
}
command=$1
shift
case $command in
install) cmd_install "$@" ;;
types) cmd_types "$@" ;;
up) cmd_up "$@" ;;
down) cmd_down "$@" ;;
reap) cmd_reap "$@" ;;
-h | --help | help) usage ;;
*)
    usage >&2
    exit 1
    ;;
esac
