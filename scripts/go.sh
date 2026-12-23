#!/bin/sh
# Builds the static library that the Go package links, go/lib/<os>_<arch>.a, for this machine or
# for the Rust target given as $1, e.g. x86_64-unknown-linux-gnu.
set -e
cd "$(dirname "$0")/.."
TARGET=${1:-$(rustc -vV | sed -n 's/^host: //p')}
case $TARGET in *linux*) OS=linux ;; *darwin*) OS=darwin ;; *windows*) OS=windows ;; esac
case $TARGET in x86_64*) ARCH=amd64 ;; aarch64*) ARCH=arm64 ;; esac
cargo rustc --release --lib --features ffi,runtime --target "$TARGET" --crate-type staticlib
mkdir -p go/lib
cp "target/$TARGET/release/libblazing_liquid.a" "go/lib/${OS}_$ARCH.a"
# Local symbols are most of the size, and of no use to the linker.
case $(uname) in Darwin) strip -S -x "go/lib/${OS}_$ARCH.a" ;; *) strip --strip-unneeded "go/lib/${OS}_$ARCH.a" ;; esac
ls -l "go/lib/${OS}_$ARCH.a"
