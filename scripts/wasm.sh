#!/bin/sh
# Builds js/liquid.wasm. Needs the wasm32-unknown-unknown target and wasm-opt (binaryen).
# Memory ends below 2 GiB, because core.js handles addresses as signed 32-bit integers.
# LEVEL=3 is about 6% faster and a third larger, LEVEL=z the smallest.
set -e
cd "$(dirname "$0")/.."
CARGO_PROFILE_RELEASE_OPT_LEVEL=${LEVEL:-s} cargo rustc --release --lib --features ffi,runtime \
  --target wasm32-unknown-unknown --crate-type cdylib -- \
  -C link-arg=--export=__stack_pointer -C link-arg=--max-memory=2147418112
wasm-opt -O3 --enable-bulk-memory --enable-mutable-globals --enable-nontrapping-float-to-int --enable-sign-ext \
  --enable-reference-types --enable-multivalue \
  target/wasm32-unknown-unknown/release/blazing_liquid.wasm -o js/liquid.wasm
ls -l js/liquid.wasm
