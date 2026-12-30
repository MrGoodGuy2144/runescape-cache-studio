#!/bin/sh
# Builds the website into web/dist. Needs nightly Rust with rust-src and wasm32-unknown-unknown,
# and wasm-bindgen-cli of the version in Cargo.toml. "web/build.sh check" only checks the code.
set -e
cd "$(dirname "$0")/.."
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-target/web}"
# Threads need atomics and shared memory; unwinding keeps a damaged file from ending a thread.
export CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_RUSTFLAGS="-Ctarget-feature=+atomics,+bulk-memory,+mutable-globals,+simd128 -Cpanic=unwind -Clink-arg=-zstack-size=8388608 -Clink-arg=--shared-memory -Clink-arg=--import-memory -Clink-arg=--max-memory=4294967296 -Clink-arg=--export=__wasm_init_tls -Clink-arg=--export=__tls_size -Clink-arg=--export=__tls_align -Clink-arg=--export=__tls_base -Clink-arg=--export=__heap_base"
# Error messages name source files; where those lie on this computer is nobody's business.
CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_RUSTFLAGS="$CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_RUSTFLAGS --remap-path-prefix=$(pwd -P)=studio --remap-path-prefix=$HOME=home"
# NAMES=1 keeps the names of functions, which makes reports of errors readable.
export CARGO_PROFILE_RELEASE_STRIP=debuginfo
set -- "${1:-build}" --lib --release --target wasm32-unknown-unknown -Zbuild-std=std,panic_unwind
if [ "$1" = check ]; then
    exec cargo "+${NIGHTLY:-nightly}" "$@"
fi
shift
# Only here is the library more than a part of the program.
cargo "+${NIGHTLY:-nightly}" rustc "$@" --crate-type cdylib
rm -rf web/dist
mkdir -p web/dist
[ -n "$NAMES" ] || strip=--remove-name-section
wasm-bindgen $strip --target web --no-typescript --out-dir web/dist --out-name studio "$CARGO_TARGET_DIR/wasm32-unknown-unknown/release/rsct.wasm"
cp web/index.html web/main.js web/worker.js web/sound.js web/_headers assets/icon.png web/dist/
ls -l web/dist
