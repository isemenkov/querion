#!/bin/sh
# The Docker tests of make test-docker, in the dev container that shares
# the network and process namespace of the docker:dind service.
set -eu
docker info --format '{{.ServerVersion}}' >/dev/null
for image in postgres:17 postgres:17-alpine mysql:8.4 mariadb:11; do
    docker pull --quiet "$image" >/dev/null
done
cargo build -p querion-db
QUERION_TEST_HELPER="${CARGO_TARGET_DIR:-target}/debug/querion-db" \
    cargo nextest run -p querion --no-fail-fast --run-ignored only --test-threads 1 \
    -E 'test(/database::docker::live::/)'
