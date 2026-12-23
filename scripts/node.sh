#!/bin/sh
# Builds the addon for Node.js and Bun, js/native/<platform>-<arch>.node, for this machine or for
# the Rust target given as $1. Without one, the package uses WebAssembly.
set -e
cd "$(dirname "$0")/.."
TARGET=${1:-$(rustc -vV | sed -n 's/^host: //p')}
case $TARGET in *linux*) OS=linux ;; *darwin*) OS=darwin ;; *) echo "unsupported: $TARGET" >&2; exit 1 ;; esac
case $TARGET in x86_64*) ARCH=x64 ;; aarch64*) ARCH=arm64 ;; esac
set --
[ $OS = darwin ] && set -- -C link-arg=-undefined -C link-arg=dynamic_lookup
cargo rustc --release --lib --features node,runtime --target "$TARGET" --crate-type cdylib -- "$@"
LIB=target/$TARGET/release/libblazing_liquid
if [ -f "$LIB.dylib" ]; then LIB=$LIB.dylib; else LIB=$LIB.so; fi
mkdir -p js/native
# A fresh file: macOS caches the signature of the old one.
rm -f "js/native/$OS-$ARCH.node"
cp "$LIB" "js/native/$OS-$ARCH.node"
ls -l "js/native/$OS-$ARCH.node"
