# Stage 1: replay a real Nasdaq day

**Goal:** read a real day of Nasdaq messages, rebuild every stock's order book, and watch it live in the browser.

No trading yet. This stage teaches the order book and Rust, and gives us something real to check against.

## The finance you need

**Order.** "I want to buy 100 shares of Apple, paying at most $200." It has a side (buy or sell), a quantity and a price.

**Limit and market orders.** A limit order names its worst acceptable price. A market order says "fill me now at whatever price is available".

**Order book.** The list of orders still waiting, per stock:

```
  SELLERS (asks)     200.03   500 shares
                     200.02   300 shares   <- best ask
  ---------------- spread: 0.02 ----------------
  BUYERS  (bids)     200.00   400 shares   <- best bid
                     199.99   900 shares
```

**Spread.** The gap between the best bid and the best ask. A small spread means it's cheap to trade.

**Trade.** Someone agrees to the other side's price. If you send "buy 300 at 200.02", you take the best ask and that line disappears.

**Price-time priority.** The best price goes first. At the same price, whoever arrived first goes first. The first version of this project got this wrong.

**Maker and taker.** The maker's order was waiting in the book. The taker's order arrived and matched it.

**Hidden orders.** Some orders don't show in the public book. Their trades appear, but we never see them waiting.

## How the feed works

ITCH doesn't send the book. It sends every change, and we rebuild the book ourselves.

| Type | Bytes | Meaning | What we do |
|---|---|---|---|
| `A` / `F` | 36 / 40 | New order | Add it at the back of its price line |
| `E` | 31 | Order executed | Subtract shares, and remove the order at zero |
| `C` | 36 | Executed at a different price | Same, but record the given price |
| `X` | 23 | Partly cancelled | Subtract shares |
| `D` | 19 | Deleted | Remove it |
| `U` | 35 | Replaced | Remove the old order, add the new one with its new number and price. Keep the side and symbol |
| `P` | 44 | Trade with a hidden order | Record the trade; **the book does not change** |
| `R`, `S`, `H` | 39, 12, 25 | Stock details, market events, halts | Update reference data |
| Others | varies | Auctions, circuit breakers and more | Skip for now, but count them |

In the sample file, each message starts with a 2-byte length. I decoded the start of `07302019.NASDAQ_ITCH50.gz` this way: 386,783 messages, and the lengths matched. That slice contained no `C` messages, so its size comes from the spec's field table.

**Double-counting trap:** executions marked non-printable are reported again later in bulk, so leave them out of volume.

## What we build

1. **Parser** (`crates/protocol`): bytes in, typed messages out. No heap allocation, and bad input returns an error instead of crashing.
2. **Order book** (`crates/book`): add, execute, cancel, delete, replace, plus best bid, best ask and depth.
3. **Replay tool** (`bins/replay`): reads a `.gz` file as a stream, at full speed or at 1x, 10x or 100x.
4. **Live view** (`web/`): pick a stock, see its depth, trades and price chart, with pause and speed controls. Updates are grouped about 60 times a second, because nobody can see more than that.

### Order book design, first version

- Price levels are kept sorted, and each level is a first-in, first-out queue.
- A map from order number to its position makes cancel and execute quick.
- Prices stay integers, in ten-thousandths of a dollar.

We start simple, measure, and only then optimise.

## Done when

- [ ] Every message in a full day parses, and unknown types are counted rather than hidden.
- [ ] No update refers to an order we don't have, and no order goes below zero shares.
- [ ] Two runs on the same file give the same final state hash.
- [ ] The best bid is never above the best ask during normal trading, or each exception is explained.
- [ ] **Priority check:** for each execution, was that order first in line at the best price? We report the percentage and explain the exceptions.
- [ ] The parser survives fuzzing, and the book passes randomised tests against a slow, obviously correct version.
- [ ] Replay speed is measured and published. Target: over 1 million messages a second on one core.
- [ ] The browser stays smooth on a busy stock at market open.

## Getting the data

Files are at `https://emi.nasdaq.com/ITCH/Nasdaq%20ITCH/`. The smallest full day I found is `12302019.NASDAQ_ITCH50.gz`, at 3.5 GB.

The server was slow when I tested it, at about 90 KB/s. At that speed the file takes around 11 hours, so download it overnight with resume enabled. Until then we use a small slice, which covers only the quiet early hours.

Data files stay out of git.

## Build order

1. Workspace, CI and the parser, tested on the small slice.
2. Order book and its randomised tests.
3. Replay tool, state hash and priority check.
4. WebSocket service and live view.
5. Full-day run, benchmarks and a short write-up.
