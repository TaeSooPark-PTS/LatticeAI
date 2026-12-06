#!/usr/bin/env bash
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
IMAGE="${LATTICE_BENCH_IMAGE:-ubuntu:24.04}"
CHECKOUT_ID="$(printf %s "$ROOT" | git hash-object --stdin)"
export TOOLCHAIN="1.100.0"
export RUNNER="0.20.1"
export MODE="${1:-check}"
case "$MODE" in
  check|update) ;;
  *) echo "usage: $0 [check|update]" >&2; exit 2 ;;
esac
docker run --rm \
  -v "$ROOT:/src" \
  -v lattice-bench-rustup:/root/.rustup \
  -v lattice-bench-cargo:/root/.cargo \
  -v "lattice-bench-target-${CHECKOUT_ID}:/target" \
  -e CARGO_TARGET_DIR=/target \
  -e TOOLCHAIN -e RUNNER -e MODE \
  -w /src \
  "$IMAGE" bash -euo pipefail -c '
    export DEBIAN_FRONTEND=noninteractive PATH=/root/.cargo/bin:$PATH
    apt-get update -qq
    apt-get install -y -qq valgrind build-essential cmake clang libclang-dev curl pkg-config python3 ca-certificates > /dev/null
    command -v rustup > /dev/null || curl -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal --default-toolchain "$TOOLCHAIN"
    rustup toolchain install "$TOOLCHAIN" --profile minimal > /dev/null
    rustup default "$TOOLCHAIN" > /dev/null
    if ! gungraun-runner --version 2> /dev/null | grep -q "$RUNNER"; then
      cargo install gungraun-runner --version "$RUNNER" --locked
    fi
    rm -rf /target/gungraun
    cargo bench --locked --manifest-path rust/Cargo.toml -p lattice-bench --bench instructions -- --allow-aslr=true --save-summary=json
    if [ "$MODE" = update ]; then
      python3 scripts/check_instruction_baseline.py --summaries /target/gungraun --update
    else
      python3 scripts/check_instruction_baseline.py --summaries /target/gungraun
    fi
  '
