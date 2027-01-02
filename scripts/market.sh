#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."

machines=1
if [ "${1:-}" = --machines ]; then
  machines=3
  shift
fi
default=target/market
if [ "$machines" = 3 ]; then default=target/market-three; fi
folder="${1:-$default}"
if [ $# -gt 0 ]; then shift; fi
if [ "$machines" = 3 ] && compgen -G "$folder/*.log" >/dev/null; then
  echo "$folder holds the log of an exchange on one machine. Name another folder."
  exit 1
fi
offset="${OPENBELL_PORT_OFFSET:-0}"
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
addresses() {
  local first=$1 list="" machine
  for ((machine = 0; machine < machines; machine++)); do
    list+="${list:+,}127.0.0.1:$((first + 20 * machine + offset))"
  done
  echo "$list"
}
orders=$(addresses 7900)
feed=$(addresses 7901)
door=$(addresses 7902)
status=$(addresses 7903)
if [ -f "$own_web" ]; then
  override=()
  if [ "$offset" != 0 ]; then override=("$door" "$feed"); fi
  if [ "$machines" = 3 ]; then override=("$door" "$feed" "$status"); fi
  (umask 077 && node web/tools/webConfig.js "$own_web" "$config" ${override[@]+"${override[@]}"} >"$web_config")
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

exchanges=()
if [ "$machines" = 1 ]; then
  "$built/openbell-exchange" --config "$config" --logs "$folder" \
    --port "$((7900 + offset))" --feed-port "$((7901 + offset))" --door-port "$((7902 + offset))" &
  exchanges+=("$!")
  started+=("$!")
else
  between=$(addresses 7950)
  for machine in 0 1 2; do
    name=$(echo ABC | cut -c "$((machine + 1))")
    mkdir -p "$folder/$name"
    "$built/openbell-exchange" --config "$config" --logs "$folder/$name" \
      --port "$((7900 + 20 * machine + offset))" \
      --feed-port "$((7901 + 20 * machine + offset))" \
      --door-port "$((7902 + 20 * machine + offset))" \
      --status-port "$((7903 + 20 * machine + offset))" \
      --machine "$name" --machines "$between" &
    exchanges+=("$!")
    started+=("$!")
    echo "machine $name is process $!"
  done
fi
"$built/openbell-marketdata" --live --config "$config" --feed "$feed" \
  --port "$((7878 + offset))" &
service=$!
started+=("$service")
if [ -f "$own_web" ]; then
  "$built/openbell-web" --config "$web_config" &
  web=$!
  started+=("$web")
fi
sleep 1
for exchange in "${exchanges[@]}"; do
  kill -0 "$exchange"
done
kill -0 "$service"
if [ -f "$own_web" ]; then
  kill -0 "$web"
  echo "now start the pages: pnpm --dir web live"
fi

"$built/openbell-bots" run --market "$market" --config "$config" \
  --orders "$orders" --feed "$feed" "$@" &
bots=$!
started+=("$bots")
wait "$bots"
