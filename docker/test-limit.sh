#!/usr/bin/env bash
# Cargo's target runner for test binaries in mutation runs, set by
# docker/mutants.sh. QUERION_TEST_DATA=<bytes> runs the test under that
# RLIMIT_DATA; QUERION_TEST_DATA=measure:<file> runs it without a limit and
# appends its peak RSS in KiB and its command line to file.
set -euo pipefail

limit=${QUERION_TEST_DATA:?QUERION_TEST_DATA is not set}
case "$limit" in
    measure:*)
        exec python3 -c '
import os, signal, sys
log, argv = sys.argv[1], sys.argv[2:]
pid = os.fork()
if pid == 0:
    signal.signal(signal.SIGPIPE, signal.SIG_DFL)
    os.execvp(argv[0], argv)
_, status, usage = os.wait4(pid, 0)
with open(log, "a") as f:
    f.write(" ".join([str(usage.ru_maxrss)] + argv) + "\n")
if os.WIFSIGNALED(status):
    signal.signal(os.WTERMSIG(status), signal.SIG_DFL)
    os.kill(os.getpid(), os.WTERMSIG(status))
sys.exit(os.waitstatus_to_exitcode(status))
' "${limit#measure:}" "$@"
        ;;
    '' | *[!0-9]*)
        echo "QUERION_TEST_DATA must be a number of bytes or measure:<file>, not $limit" >&2
        exit 2
        ;;
esac

if command -v prlimit >/dev/null; then
    exec prlimit --data="$limit" -- "$@"
fi
# ulimit -d takes KiB.
ulimit -d $((limit / 1024))
exec "$@"
