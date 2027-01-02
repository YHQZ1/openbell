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

targets=(parse frames ouch_inbound ouch_outbound soup peer status)

seeds=target/seeds
for target in "${targets[@]}"; do
  mkdir -p "$seeds/$target" "corpus/$target"
done
mkdir -p target/logs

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

alpha() { head -c "$1" /dev/zero | tr '\0' ' '; }

ouch="$seeds/ouch_inbound"
{ printf 'O' && zeros 4 && printf 'B' && zeros 20 && printf '0YPNN' && alpha 14 && zeros 2; } >"$ouch/enter"
{ printf 'U' && zeros 20 && printf '0YN' && alpha 14 && zeros 2; } >"$ouch/replace"
{ printf 'X' && zeros 10; } >"$ouch/cancel"
{ printf 'X' && zeros 9 && printf '\3\2\34\1'; } >"$ouch/cancel-with-option"

ouch="$seeds/ouch_outbound"
{ printf 'S' && zeros 8 && printf 'S'; } >"$ouch/system"
{ printf 'A' && zeros 12 && printf 'B' && zeros 20 && printf '0Y' && zeros 8 && printf 'ONNL' && alpha 14 && zeros 2; } >"$ouch/accepted"
{ printf 'U' && zeros 16 && printf 'B' && zeros 20 && printf '0Y' && zeros 8 && printf 'ONNL' && alpha 14 && zeros 2; } >"$ouch/replaced"
{ printf 'C' && zeros 16 && printf 'U'; } >"$ouch/canceled"
{ printf 'D' && zeros 16 && printf 'Q' && zeros 12 && printf 'AO'; } >"$ouch/aiq-canceled"
{ printf 'E' && zeros 24 && printf 'A' && zeros 10; } >"$ouch/executed"
{ printf 'J' && zeros 12 && printf '\0\17' && alpha 14; } >"$ouch/rejected"

soup="$seeds/soup"
{ printf '\7\1\2\3' && printf '\0\57Luser  password  ' && alpha 29 && printf '1\0\1R\0\1O'; } >"$soup/client"
{ printf '\7\1\2\3' && printf '\0\37A' && alpha 29 && printf '1\0\2JA\0\3Shi\0\1H\0\1Z\0\3+hi'; } >"$soup/server"

peer="$seeds/peer"
{ printf '\1OBELPEER\0\1\0' && zeros 36; } >"$peer/hello"
{ printf '\2' && zeros 8 && printf '\1' && zeros 24; } >"$peer/ask-vote"
{ printf '\4' && zeros 40 && printf '\0\1' && zeros 7 && printf '\1' && zeros 7 && printf '\1\0\0\0\1\1\65\114\31' && zeros 11 && printf '\1Z'; } >"$peer/append"
{ printf '\6' && zeros 16 && printf '\1' && zeros 16; } >"$peer/check"

printf 'openbell 1 B trading 5 1234 1230\n' >"$seeds/status/line"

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
