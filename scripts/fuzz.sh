#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/../fuzz"

seconds="${1:-10}"
if ! [[ "$seconds" =~ ^[1-9][0-9]*$ ]]; then
  echo "usage: ./scripts/fuzz.sh [seconds per target]"
  exit 2
fi

command -v cargo-fuzz >/dev/null || {
  echo "missing cargo-fuzz, install it with: cargo install --locked cargo-fuzz@0.13.2"
  exit 1
}

zeros() { head -c "$1" /dev/zero; }

message() {
  local kind="$1" len="$2"
  printf '%s' "$kind"
  case "$kind" in
    A | F) zeros 18 && printf 'B' && zeros $((len - 20)) ;;
    C) zeros 30 && printf 'Y' && zeros $((len - 32)) ;;
    *) zeros $((len - 1)) ;;
  esac
}

frame() {
  printf '\0'
  printf "\\$(printf '%03o' "$2")"
  message "$1" "$2"
}

seeds=target/seeds
mkdir -p "$seeds/parse" "$seeds/frames" corpus/parse corpus/frames target/logs

stream="$seeds/frames/whole"
printf '\203' >"$stream"
for spec in S:12 W:12 D:19 B:19 Y:20 N:20 h:21 X:23 H:25 L:26 K:28 E:31 U:35 V:35 J:35 \
  A:36 C:36 R:39 F:40 Q:40 P:44 O:48 I:50; do
  kind="${spec%:*}"
  len="${spec#*:}"
  message "$kind" "$len" >"$seeds/parse/$kind-$len"
  frame "$kind" "$len" >>"$stream"
done
{ printf '\0' && frame D 19 && printf '\0'; } >"$seeds/frames/cut-in-length"
{ printf '\1' && frame D 19 && printf '\0\044A'; } >"$seeds/frames/cut-in-frame"

targets=(parse frames)
cargo fuzz build --fuzz-dir .

pids=()
for target in "${targets[@]}"; do
  cargo fuzz run --fuzz-dir . "$target" "corpus/$target" "$seeds/$target" -- \
    -max_total_time="$seconds" -timeout=10 -print_final_stats=1 \
    >"target/logs/$target.log" 2>&1 &
  pids+=("$!")
done

failed=0
for i in "${!targets[@]}"; do
  log="target/logs/${targets[$i]}.log"
  if wait "${pids[$i]}"; then
    printf '\n== %s passed\n' "${targets[$i]}"
    grep -E 'DONE|^stat::number_of_executed_units' "$log"
  else
    printf '\n== %s FAILED\n' "${targets[$i]}"
    cat "$log"
    failed=1
  fi
done
exit "$failed"
