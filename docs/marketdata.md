# Market data messages

What `bins/marketdata` and the terminal say to each other over a WebSocket, version 1. The service either replays a file, [as designed in stage 1](stage-1-replay.md#live-view-first-version), or follows our own exchange in [live mode](#live-mode). What follows describes replay, and the last section says what live mode changes.

## Connection

The address is `ws://127.0.0.1:7878/ws`. The `--port` option changes the port.

- The `Origin` header must be `http` or `https` on `localhost` or `127.0.0.1`, with any port. Anything else gets HTTP status 403.
- Each connection plays the file from the start time, with its own pause and speed. Nothing is remembered after it closes.
- A fifth viewer gets a `busy` error and is closed.
- A message from the browser longer than 4,096 bytes closes the connection, and so does sending commands much faster than they are handled.

Every message is one JSON object in a text frame, with `"v": 1` and a `type`. Prices are whole numbers of ten-thousandths of a dollar. Times are milliseconds since midnight in New York, by the exchange's clock in the file.

The same examples of each server message are checked by the Rust and the TypeScript tests: [messages.json](../bins/marketdata/tests/messages.json).

## From the server

| `type` | Fields | When |
|---|---|---|
| `hello` | `date`, as `2019-07-30`, or `null` if the file name does not give it | First |
| `instruments` | `symbols`, every stock the file has listed so far, in order | Once the first fast-forward ends, and again if a stock is listed later |
| `stock` | `symbol`, `trades` (up to 50, newest first) | After a `select` or `restart`. Forget the history of the screen, then fill the trade list from this |
| `update` | See below | At most about 60 a second, only when something changed |
| `error` | `code` (`bad-message`, `unknown-symbol` or `busy`), `message` | After a command that could not be done |

An `update` has:

| Field | Meaning |
|---|---|
| `time` | Market time now |
| `paused`, `speed` | As the server has them. `speed` is 1, 10 or 100 |
| `seeking` | Reading quickly towards the start time |
| `ended` | `null`, `complete`, `cut-off` (the file stops in the middle) or `failed` (it could not be read) |
| `faults` | Messages in the file that could not be read or did not fit a book. Above zero, the books may be wrong |
| `symbol` | The selected stock, or `null` |
| `last` | Price of its last trade, or `null` |
| `bids`, `asks` | Up to 32 levels each, best first, as `[price, shares]` |
| `trades` | Trades since the last update, newest first, at most 50 |
| `samples` | Samples since the last update, oldest first, at most 4,096 |

A **trade** is `{"id", "time", "price", "shares", "taker"}`. `taker` is `buy`, `sell`, or `null` when the feed does not say, which is the case for trades against hidden orders. `id` only tells trades apart.

A **sample** is the book and volume at a multiple of 500 ms of market time: `time`, `bids`, `asks`, `last`, and the shares traded since the previous sample as `bought`, `sold` and `hidden`, named by the taker.

## From the browser

| Message | Effect |
|---|---|
| `{"v":1,"type":"select","symbol":"AAPL"}` | Send this stock |
| `{"v":1,"type":"pause","paused":true}` | Stop or continue market time |
| `{"v":1,"type":"speed","speed":100}` | 1, 10 or 100 |
| `{"v":1,"type":"restart"}` | Back to the start time, not paused, same stock and speed |

An unknown or badly formed message gets an `error` and changes nothing.

## Live mode

```bash
cargo run --release -p openbell-marketdata -- --live --config target/market/exchange.json
```

[`./scripts/market.sh`](code-guide.md#running-them) does this for you, beside the exchange and the bots.

| Option | Meaning |
|---|---|
| `--live` | Follow an exchange instead of playing a file |
| `--config FILE` | The exchange's config. Only its feed username and password are read |
| `--feed ADDRESS` | The exchange's feed, `127.0.0.1:7901` if left out. [Several with commas](replication.md#how-a-client-finds-the-leader) for three machines. A viewer then sees `lost` briefly when the leader dies, or nothing but a pause of about 3 s if it freezes |
| `--port N` | As for replay |

The password is never sent to a browser or printed, and it cannot be given on the command line.

**One more message from the server**, sent after `hello` and again each time the state changes:

| `type` | Fields |
|---|---|
| `feed` | `state` (`connecting`, `catching-up`, `live`, `lost` or `broken`), `date` of the trading day or `null`, and `reason`, a sentence when `broken` and `null` otherwise |

The states are explained in the [code guide](code-guide.md#live-mode).

**What differs from replay:**

| Part | Live mode |
|---|---|
| Times | Milliseconds since midnight UTC of the trading day, by the exchange's clock |
| `instruments` | Sent once `live`, and again if the list changes |
| `update` | `paused` is `false`, `speed` is 1, `ended` is `null`, and `seeking` means catching up. None is sent while `connecting` or `broken` |
| `pause`, `speed`, `restart` | Refused with a `bad-message` error |
| Who sees what | Every viewer sees the same market. Joining gives the book now and the last 50 trades |
| Viewers | Up to 1,024. The next gets `busy` |

A viewer that reads too slowly misses versions of the book and trades beyond the newest 50. It never delays the others. How many viewers it serves in practice is in the [benchmarks](benchmarks.md#the-live-feed-to-viewers).
