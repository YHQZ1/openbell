#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."

folder="${1:-target/market}"
if [ $# -gt 0 ]; then shift; fi
market=bins/bots/market.json
config="$folder/exchange.json"
day="$(date -u +%Y%m%d)"

cargo build --release --locked -p openbell-exchange -p openbell-bots -p openbell-marketdata
built="${CARGO_TARGET_DIR:-target}/release"
mkdir -p "$folder"
[ -f "$config" ] || "$built/openbell-bots" prepare --market "$market" --config "$config"

started=()
stop() {
  for process in ${started[@]+"${started[@]}"}; do
    kill "$process" 2>/dev/null || true
  done
  wait
}
trap stop EXIT
trap 'exit 130' INT
trap 'exit 143' TERM HUP

"$built/openbell-exchange" --config "$config" --log "$folder/$day.log" --day "$day" &
exchange=$!
started+=("$exchange")
"$built/openbell-marketdata" --live --config "$config" &
service=$!
started+=("$service")
sleep 1
kill -0 "$exchange"
kill -0 "$service"

"$built/openbell-bots" run --market "$market" --config "$config" "$@" &
bots=$!
started+=("$bots")
wait "$bots"
