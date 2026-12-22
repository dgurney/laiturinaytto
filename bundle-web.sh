#!/bin/sh
set -eu

cd "$(dirname "$0")"
target=${CARGO_TARGET_DIR:-target}
out="$target/web"
cargo build --locked --release --target wasm32-unknown-unknown --target-dir "$target"
wasm-bindgen --target web --no-typescript --remove-name-section --out-dir "$out" \
    "$target/wasm32-unknown-unknown/release/laiturinaytto.wasm"
cp web/index.html web/timetable.js "$out/"
printf 'Static site ready in %s/\n' "$out"
