#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."

folder="${1:-target/market}"
if [ $# -gt 0 ]; then shift; fi
market=bins/bots/market.json
config="$folder/exchange.json"
own_web=bins/web/config.json
web_config="$folder/web.json"

packages=(-p openbell-exchange -p openbell-bots -p openbell-marketdata)
if [ -f "$own_web" ]; then
  command -v node >/dev/null || {
    echo "the web service needs node to prepare its config"
    exit 1
  }
  packages+=(-p openbell-web)
fi
cargo build --release --locked "${packages[@]}"
built="${CARGO_TARGET_DIR:-target}/release"
mkdir -p "$folder"
[ -f "$config" ] || "$built/openbell-bots" prepare --market "$market" --config "$config"
if [ -f "$own_web" ]; then
  (umask 077 && node web/tools/webConfig.js "$own_web" "$config" >"$web_config")
  chmod 600 "$web_config"
fi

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

"$built/openbell-exchange" --config "$config" --logs "$folder" &
exchange=$!
started+=("$exchange")
"$built/openbell-marketdata" --live --config "$config" &
service=$!
started+=("$service")
if [ -f "$own_web" ]; then
  "$built/openbell-web" --config "$web_config" &
  web=$!
  started+=("$web")
fi
sleep 1
kill -0 "$exchange"
kill -0 "$service"
if [ -f "$own_web" ]; then
  kill -0 "$web"
  echo "now start the pages: pnpm --dir web live"
fi

"$built/openbell-bots" run --market "$market" --config "$config" "$@" &
bots=$!
started+=("$bots")
wait "$bots"
