# Stage 1: replay a real Nasdaq day

**Goal:** read a real day of Nasdaq messages, rebuild every stock's order book, and watch it live in the browser.

No trading yet. This stage teaches the order book and Rust, and gives us something real to check against.

New to trading? Read [finance.md](finance.md) first.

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
4. **Live view** (`web/`): pick a stock, see its depth, trades and price chart, with pause and speed controls. Updates are grouped about 60 times a second, because nobody can see more than that. The screen is built, on simulated data behind the `MarketSource` interface in [types.ts](../web/src/market/types.ts). A WebSocket source will replace the simulated one.

### Order book design, first version

**Status:** built in `crates/book`, January 2027. The [code guide](code-guide.md#the-order-book) walks through it. Each stock has its own book.

| Piece | Rust type | Why |
|---|---|---|
| Prices, in order | `BTreeMap` for each side | Stays sorted, so the best price is at one end |
| Queue at each price | Linked list, using positions in a `Vec` | First in, first out, and removing from the middle does not search or shift |
| Finding an order | `HashMap` from order number to position | Cancels give only the order number |

The `Vec` owns every order and the links are plain numbers, which avoids shared ownership. Freed positions are reused.

**Behaviour:**

- A replaced order gets its new number and goes to the back of the queue at its new price. It keeps its side and stock.
- An order at zero shares is removed, and so is a price with no orders.
- Executing and cancelling do the same thing to the book, so both use one action, `reduce`.
- Adding, replacing or removing zero shares returns an error. It would mean the feed or our reading of it is wrong.
- An unknown order, a repeated order number, or removing more shares than remain returns an error and leaves the book unchanged.
- Nothing visible outside the book may depend on `HashMap` order.
- Prices stay integers, in ten-thousandths of a dollar.

**Tests:** run the same random actions through this book and a slow one that scans a plain list, and compare them after every action. The price priority and cancelled order bugs in [lessons](lessons-from-v1.md) get their own regression tests.

We start simple, measure, and only then optimise.

### Replay checks, first version

**Status:** built in `bins/replay`, January 2027. Each stock, named by its `locate` number, has its own book.

**Messages that do not fit.** An unknown order, a repeated order number, too many shares or zero shares means the feed or our reading of it is wrong. The replay counts each kind, shows the first one, carries on, and exits with an error at the end.

**Priority check.** Before each execution (`E` or `C`) is applied, we ask whether that order is first in line at the best price on its side. We report how many were, as a count and a percentage rounded down. An exception is not an error, because real markets have legitimate ones, for example when an auction trades many orders at one price.

**Locked and crossed check.** After each accepted change, we compare that stock's best bid and best ask. Equal ([locked](finance.md#the-order-book)) and above (crossed) are counted separately. Neither fails the run.

**State hash.** One 64-bit number that stands for every waiting order in every book. Each order becomes 19 bytes, all big-endian:

| Bytes | Field |
|---|---|
| 2 | `locate` |
| 1 | Side, `B` or `S` |
| 4 | Price |
| 8 | Order number |
| 4 | Shares left |

Stocks go in `locate` order, bids before asks, and each side in priority order. A stock with no waiting orders adds nothing. The bytes go through 64-bit FNV-1a: start at `0xcbf29ce484222325`, then for each byte, XOR it in and multiply by `0x100000001b3`, keeping the lowest 64 bits.

**Why FNV-1a.** It is a few lines with no dependency, and it is fully defined, so it gives the same result on every machine and Rust version. The standard library's default hasher promises neither. Every record has the same length, so two different lists of orders never produce the same bytes. Two different byte streams can still share a hash. That is very unlikely by accident, but FNV is not secure against someone trying to cause it.

The hash covers the final books only, not symbols, trades or the counts above.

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
