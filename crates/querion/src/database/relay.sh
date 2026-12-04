# shellcheck shell=sh
# Runs inside a container through `docker exec -i`: joins stdin and stdout
# to the server's port on the container's loopback, 127.0.0.1 else ::1,
# and ends when either side closes. $1 is the port. Exits 3 when the
# image has none of the tools.
port=$1
if command -v bash >/dev/null 2>&1 && command -v cat >/dev/null 2>&1; then
    # A background job reads /dev/null unless given its stdin, hence fd 4.
    # shellcheck disable=SC2016
    exec bash -c '
        { exec 3<>"/dev/tcp/127.0.0.1/$1"; } 2>/dev/null \
            || { exec 3<>"/dev/tcp/::1/$1"; } 2>/dev/null \
            || exit 1
        exec 4<&0
        cat <&3 & down=$!
        cat <&4 >&3 & up=$!
        wait -n
        kill "$down" "$up" 2>/dev/null
    ' querion-relay "$port"
fi
if command -v socat >/dev/null 2>&1; then
    socat - "TCP4:127.0.0.1:$port" 2>/dev/null || exec socat - "TCP6:[::1]:$port"
    exit
fi
if command -v nc >/dev/null 2>&1; then
    # OpenBSD's nc keeps the connection after stdin ends unless given -N.
    if nc -h 2>&1 | grep -q -- '[[:space:]]-N[[:space:]]'; then
        nc -N 127.0.0.1 "$port" || exec nc -N ::1 "$port"
    else
        nc 127.0.0.1 "$port" || exec nc ::1 "$port"
    fi
    exit
fi
echo "querion-relay: no bash, nc or socat" >&2
exit 3
