#!/bin/sh
# Builds an engine in a container with no network and copies out the program.
#   scripts/build.sh path/to/engine output-file
set -eu
source=$(realpath "$1")
out=$(realpath -m "$2")
name="tripawn-build-$$"
trap 'docker rm -f "$name" >/dev/null 2>&1 || true' EXIT
docker run --name "$name" --network none --cap-drop ALL --security-opt no-new-privileges \
  --memory 6g --pids-limit 512 -v "$source:/source:ro" -e CARGO_TARGET_DIR=/tmp/target -w /source \
  rust:1.90-slim-bookworm timeout 900 cargo build --release --offline --locked
docker cp -q "$name:/tmp/target/release/tripawn" "$out"
# A link here could point the referee at some other file on this machine.
test -f "$out" && test ! -L "$out"
chmod 755 "$out"
