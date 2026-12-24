#!/bin/bash
# Fuzz tests on the normal, stable compiler. See README.md.
#   run.sh build [TARGET...]            build (all without the target "settings")
#   run.sh seeds                        make the files to start from
#   run.sh fuzz TARGET SECONDS [ARGS]   search; ARGS are options of libFuzzer
#   run.sh repeat TARGET FILE...        try files once
#   run.sh sync                         take the versions of the main Cargo.lock
# CARGO is the command to use for cargo. SEED_CORPUS is a folder with more files to
# start from, up to 200 KB each; these and what comes of them stay in target/.
# SANITIZER=none builds without the address sanitizer.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
cd "$here"
cargo=${CARGO:-cargo}
host=$(rustc -vV | sed -n 's/^host: //p')
bin=${FUZZ_BIN:-$here/target/$host/release}
work=${FUZZ_WORK:-$here/target/work}

build() {
  # Our own code and the C codecs count what they reach (sancov is in the stable
  # compiler), and the address sanitizer watches the C code and every allocation.
  # It cannot watch accesses in Rust code without a nightly compiler.
  local c="-g -fno-omit-frame-pointer -fsanitize-coverage-ignorelist=$here/c-coverage-ignore.txt"
  local flags="--cfg fuzzing -Cpasses=sancov-module -Cllvm-args=-sanitizer-coverage-level=4
    -Cllvm-args=-sanitizer-coverage-inline-8bit-counters -Cllvm-args=-sanitizer-coverage-pc-table
    -Cllvm-args=-sanitizer-coverage-trace-compares -Ccodegen-units=1 -Cforce-frame-pointers=yes"
  if [ "${SANITIZER:-address}" = address ]; then
    c="$c -fsanitize=address,fuzzer-no-link -fsanitize-ignorelist=$here/c-address-ignore.txt"
    if [ "$(uname)" = Darwin ]; then
      # rustc keeps clang from adding it.
      local lib; lib=$(clang -print-resource-dir)/lib/darwin
      flags="$flags -Clink-arg=$lib/libclang_rt.asan_osx_dynamic.dylib -Clink-arg=-Wl,-rpath,$lib"
    else
      flags="$flags -Clinker=clang -Clink-arg=-fsanitize=address"
    fi
  else
    c="$c -fsanitize=fuzzer-no-link"
  fi
  local name=${host//-/_}
  export "CFLAGS_$name=$c" "CXXFLAGS_$name=$c"
  [ "$(uname)" = Darwin ] || export "CC_$name=clang" "CXX_$name=clang++"
  # With --target the flags do not go to build scripts.
  RUSTFLAGS="$flags" "$cargo" build --locked --release --target "$host" "$@"
}

limits() {
  export ASAN_OPTIONS="detect_leaks=0:allocator_may_return_null=0:${ASAN_OPTIONS:-}"
  export TMPDIR=$work/tmp
  mkdir -p "$TMPDIR"
  # As the threads of the program. The main thread takes it at the start.
  ulimit -s 2048
}

case "${1:-}" in
  build)
    shift
    [ $# -gt 0 ] || { build --package viewer-fuzz; exit; }
    names=()
    for t in "$@"; do
      # It has a package of its own because it needs all of the program.
      if [ "$t" = settings ]; then build --package viewer-fuzz-app; else names+=(--bin "$t"); fi
    done
    [ ${#names[@]} = 0 ] || build --package viewer-fuzz "${names[@]}" ;;
  seeds)
    build --bin seeds
    rm -rf "$work/seeds"
    "$bin/seeds" "$work/seeds" ;;
  fuzz)
    target=$2 seconds=$3; shift 3
    limits
    mkdir -p "$work/corpus/$target" "$work/found/$target"
    folders=("$work/corpus/$target" "$work/seeds/$target")
    case "$target" in
      dicom_file|transcode|library_import)
        [ -z "${SEED_CORPUS:-}" ] || folders+=("$SEED_CORPUS") ;;
    esac
    # One process and thread, 2 GB, 10 s for each input.
    status=0
    nice "$bin/$target" -max_total_time="$seconds" -rss_limit_mb=2048 -timeout=10 \
      -max_len="${MAX_LEN:-65536}" -print_final_stats=1 -use_value_profile=0 \
      -artifact_prefix="$work/found/$target/" "$@" "${folders[@]}" || status=$?
    rm -rf "$TMPDIR"/viewer-fuzz-*
    exit $status ;;
  repeat)
    target=$2; shift 2
    limits
    "$bin/$target" -rss_limit_mb=2048 -timeout=10 "$@" ;;
  sync)
    cp ../Cargo.lock Cargo.lock
    "$cargo" metadata --format-version 1 > /dev/null ;;
  *) sed -n '2,12p' "$0"; exit 2 ;;
esac
