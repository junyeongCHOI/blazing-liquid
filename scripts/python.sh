#!/bin/sh
# Builds python/blazing_liquid/_native.abi3.so for development. Use `pip wheel python/` for a wheel.
set -e
cd "$(dirname "$0")/.."
[ "$(uname)" = Darwin ] && set -- -C link-arg=-undefined -C link-arg=dynamic_lookup
cargo rustc --release --lib --features python,runtime --crate-type cdylib -- "$@"
LIB=target/release/libblazing_liquid
if [ -f $LIB.dylib ]; then LIB=$LIB.dylib; else LIB=$LIB.so; fi
# A fresh file: macOS caches the signature of the old one.
rm -f python/blazing_liquid/_native.abi3.so
cp $LIB python/blazing_liquid/_native.abi3.so
ls -l python/blazing_liquid/_native.abi3.so
