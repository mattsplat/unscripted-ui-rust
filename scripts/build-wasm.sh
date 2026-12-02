#!/bin/sh
# Builds a components crate for the browser, and writes its .wasm where the app serves it.
#
#   scripts/build-wasm.sh path/to/components path/to/app/public/app.wasm
#
# Needs the wasm32-wasip1 target (rustup target add wasm32-wasip1). Shrinks the result with
# wasm-opt when it's installed (Binaryen), which is worth it for production.
set -e
crate="${1:?usage: $0 path/to/components path/to/out.wasm}"
out="${2:?usage: $0 path/to/components path/to/out.wasm}"
name="$(sed -n 's/^name *= *"\(.*\)"/\1/p' "$crate/Cargo.toml" | head -1 | tr - _)"
target_dir="$(cd "$crate" && cargo metadata --format-version 1 --no-deps | sed -n 's/.*"target_directory":"\([^"]*\)".*/\1/p')"
(cd "$crate" && cargo build --release --target wasm32-wasip1 --lib)
built="$target_dir/wasm32-wasip1/release/$name.wasm"
mkdir -p "$(dirname "$out")"
if command -v wasm-opt >/dev/null 2>&1; then
  wasm-opt -Oz --enable-bulk-memory --enable-sign-ext --enable-nontrapping-float-to-int "$built" -o "$out"
else
  cp "$built" "$out"
fi
echo "built $out ($(wc -c < "$out" | tr -d ' ') bytes, $(gzip -9c "$out" | wc -c | tr -d ' ') gzipped)"
