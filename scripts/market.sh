#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."

folder="${1:-target/market}"
if [ $# -gt 0 ]; then shift; fi
market=bins/bots/market.json
config="$folder/exchange.json"
day="$(date -u +%Y%m%d)"

cargo build --release --locked -p openbell-exchange -p openbell-bots
built="${CARGO_TARGET_DIR:-target}/release"
mkdir -p "$folder"
[ -f "$config" ] || "$built/openbell-bots" prepare --market "$market" --config "$config"

"$built/openbell-exchange" --config "$config" --log "$folder/$day.log" --day "$day" &
exchange=$!
trap 'kill "$exchange" 2>/dev/null || true' EXIT
sleep 1
kill -0 "$exchange"

"$built/openbell-bots" run --market "$market" --config "$config" "$@"
