#!/usr/bin/env bash
set -euo pipefail

script_dir="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
repo_root="$(cd -- "$script_dir/../.." && pwd)"
build_dir="${RODENT_SPIKE_BUILD_DIR:-$repo_root/.tmp/rodent-wasm-spike-build}"
source_dir="$build_dir/upstream"
evidence_dir="$build_dir/evidence"

readonly rodent_commit="5760f4752a84172ffc20fa28f542bdf86f77dcec"
readonly rodent_url="https://github.com/nescitus/Rodent-IV.git"

if ! command -v em++ >/dev/null 2>&1; then
  printf '%s\n' 'em++ is required; provision the pinned Emscripten SDK with the dispatchable CI workflow.' >&2
  exit 1
fi
if ! command -v git >/dev/null 2>&1; then
  printf '%s\n' 'git is required to fetch the pinned upstream Rodent source.' >&2
  exit 1
fi

mkdir -p "$build_dir" "$evidence_dir"
if [[ ! -d "$source_dir/.git" ]]; then
  git init "$source_dir"
  git -C "$source_dir" remote add origin "$rodent_url"
fi
git -C "$source_dir" fetch --depth=1 origin "$rodent_commit"
git -C "$source_dir" checkout --detach --force FETCH_HEAD
test "$(git -C "$source_dir" rev-parse HEAD)" = "$rodent_commit"

patch --forward --batch -d "$source_dir" -p1 < "$script_dir/patches/emscripten-worker-bridge.patch"

test -s "$source_dir/books/guide.bin"
test -s "$source_dir/books/rodent.bin"
test -s "$source_dir/personalities/basic.ini"
test -s "$source_dir/personalities/alekhine.txt"

em++ "$source_dir"/sources/src/*.cpp \
  -std=c++14 \
  -O2 \
  -DNDEBUG \
  -DNO_THREADS \
  -DBOOKSPATH=/books/ \
  -DPERSONALITIESPATH=/personalities/ \
  -sPTHREADS=0 \
  -sASYNCIFY \
  -sEXIT_RUNTIME=1 \
  -sALLOW_MEMORY_GROWTH=1 \
  -sENVIRONMENT=web,worker \
  --preload-file "$source_dir/books@/books" \
  --preload-file "$source_dir/personalities@/personalities" \
  -o "$build_dir/rodent.js"

mkdir -p "$build_dir/harness"
install -m 0644 "$script_dir/engine-worker.js" "$build_dir/harness/engine-worker.js"
install -m 0644 "$script_dir/harness.html" "$build_dir/harness/index.html"
{
  printf 'Rodent upstream URL: %s\n' "$rodent_url"
  printf 'Rodent upstream commit: %s\n' "$rodent_commit"
  printf 'Emscripten SDK: 4.0.10 (emsdk commit 62a853cd3b3134398ce85cde8bb5cbb2ef0194cb)\n'
  printf 'Threading: NO_THREADS and -sPTHREADS=0\n'
  printf '\n'
  em++ --version
  printf '\n'
  git -C "$source_dir" status --short
  sha256sum "$build_dir/rodent.js" "$build_dir/rodent.wasm" "$build_dir/rodent.data"
} | tee "$evidence_dir/build-manifest.txt"
