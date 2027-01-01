# Stage 1: replay a real Nasdaq day

**Goal:** read a real day of Nasdaq messages, rebuild every stock's order book, and watch it live in the browser.

No trading yet. This stage teaches the order book and Rust, and gives us something real to check against.

New to trading? Read [finance.md](finance.md) first.

## How the feed works

ITCH doesn't send the book. It sends every change, and we rebuild the book ourselves.

| Type | Bytes | Meaning | What we do |
|---|---|---|---|
| `A` / `F` | 36 / 40 | New order | Add it to its price line, in order of order number |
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
4. **Live view** (`web/`): pick a stock, see its depth, trades and price chart, with pause and speed controls. Updates are grouped about 60 times a second, because nobody can see more than that. The screen is built, on simulated data behind the `MarketSource` interface in [types.ts](../web/src/market/types.ts). A WebSocket source reads recorded data through the [service below](#live-view-first-version).

### Order book design, first version

**Status:** built in `crates/book`, January 2027. The [code guide](code-guide.md#the-order-book) walks through it. Each stock has its own book.

| Piece | Rust type | Why |
|---|---|---|
| Prices, in order | `BTreeMap` for each side | Stays sorted, so the best price is at one end |
| Queue at each price | Linked list, using positions in a `Vec` | Lowest order number first, and removing from the middle does not search or shift |
| Finding an order | `HashMap` from order number to position | Cancels give only the order number |

The `Vec` owns every order and the links are plain numbers, which avoids shared ownership. Freed positions are reused.

**Behaviour:**

- Orders at one price queue by order number, not by when the feed announced them. The two differ only around the opening: see the [full day](#the-full-day).
- A replaced order gets its new number, which decides its place at its new price. New numbers are higher, so it normally goes to the back. It keeps its side and stock.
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

**Priority check.** Before each execution (`E` or `C`) is applied, we ask whether that order is first in line at the best price on its side. We report how many were, as a count and a percentage rounded down. Executions of an order at the best price, but at a better price than the order showed, are counted on their own. So are all the others. An exception is not an error, because real markets have legitimate ones, for example when an auction trades many orders at one price.

**Locked and crossed check.** After each accepted change, we compare that stock's best bid and best ask. Equal ([locked](finance.md#the-order-book)) and above (crossed) are counted separately. Either one while the stock is halted, paused or taking quotes only goes into a third count, because orders are then collected without being matched. None of them fails the run.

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

The hash covers the books only, not symbols, trades or the counts above.

It is printed at the end and at the start of each hour. The hourly ones matter for a full day, because the books are empty at the end of it and every empty market has the same hash.

### Live view, first version

**Status:** built in `bins/marketdata` and `web/`, January 2027. The [code guide](code-guide.md#the-market-data-service) walks through it. The messages are listed in [marketdata.md](marketdata.md).

`bins/marketdata` plays a recorded file over a WebSocket, and the terminal reads it.

```bash
cargo run --release -p openbell-marketdata -- data/07302019-slice.gz --from 04:00
```

**Who can connect.** It listens on 127.0.0.1 only, because the licence of the sample data is unknown. A WebSocket is refused unless its `Origin` header is `localhost` or `127.0.0.1`, so a web page from elsewhere cannot read the data through your browser. At most 4 viewers are served at once.

**One replay for each viewer.** Each connection reads the file itself, so pause, speed and restart affect only that viewer. The cost is one set of books per viewer.

**Threads.** Replaying is CPU work, so each viewer gets an ordinary thread. tokio's async threads only move bytes to and from sockets.

**Pacing.** Market time moves by the real time that passed, times the speed. One step never counts more than 100 ms of real time, and reads at most 200,000 messages. When the computer cannot keep up, the replay runs slower than asked and never jumps or builds up a debt.

**Where it starts.** Without `--from`, it reads quickly up to the first order, so the list of stocks is there at once. With `--from HH:MM`, it reads quickly up to that time. Books are built on the way.

**Slow browsers.** The thread builds a message only when the socket has room for one. Until then it keeps replaying, and holds at most the newest state, 50 new trades and 4,096 samples. Older ones are dropped, so the chart of a slow browser can have a gap. Nothing queues without limit.

**Grouping.** At most about 60 updates a second, each with the newest book and everything since the last one.

**History starts when a stock is picked.** Depth samples are taken only for the stock being watched, and not while fast-forwarding. Keeping them for every stock would cost hundreds of megabytes and a lot of CPU: one sample holds up to 64 price levels, and a day has thousands of stocks. So the charts start empty after switching stocks. The last 50 trades and the last price are kept for every stock, about 2 KB each, so the trade list is filled at once. With 65,536 stocks, the most a file can name, that is under 150 MB.

**Trades.**

| Message | Trade shown | Taker |
|---|---|---|
| `E` | At the waiting order's price | The opposite side to the waiting order |
| `C`, printable | At the price in the message | The opposite side to the waiting order |
| `C`, non-printable | None, and no volume, because it is reported again in bulk | |
| `P` | At the price in the message. The book does not change | Unknown |

`P` is a trade against a [hidden order](finance.md#orders). It is a real trade, so it counts towards volume and the last price. Its side field cannot be used: the ITCH specification says it has always been `B` since 2014. The bulk reports (`Q`) are not decoded yet, so auction trades, such as the opening, do not appear.

**Missing values.** A recorded file has no company names and no previous close. The screen shows them as missing and does not invent them.

**Depth heatmap on real prices.** US stocks are quoted in cents at $1 and above, and in hundredths of a cent below. One heatmap row covers as many of these steps as are needed to keep at most 160 rows, and adds up the shares inside it. The price range always covers the traded prices and the 8 best levels on each side. Levels more than 5% (or 100 steps) from the last trade are left off, so one far-off order does not flatten the chart. Before the first trade, each side is measured from its own best price, so both best quotes are always covered.

## Done when

- [x] Every message in a full day parses, and unknown types are counted rather than hidden.
- [x] No update refers to an order we don't have, and no order goes below zero shares.
- [x] Two runs on the same file give the same final state hash.
- [x] The best bid is never above the best ask during normal trading, or each exception is explained.
- [x] **Priority check:** for each execution, was that order first in line at the best price? We report the percentage and explain the exceptions.
- [x] The parser survives fuzzing, and the book passes randomised tests against a slow, obviously correct version.
- [x] Replay speed is measured and published. Target: over 1 million messages a second on one core.
- [x] The browser stays smooth on a busy stock at market open.

The evidence is in the next section, in [testing](testing.md) and in [benchmarks](benchmarks.md#a-full-day).

## The full day

30 December 2019, `12302019.NASDAQ_ITCH50.gz`, run on 1 January 2027.

| | |
|---|---|
| Messages | 268,744,780, all parsed |
| Changes to the books | 263,241,937, none refused |
| Executions | 5,822,741 |
| Orders left at the end | 0 |

A separate C++ program rebuilt the same day. Its state hash matched ours at the start of every hour from 05:00 to 20:00, and so did a second run of ours.

### What it taught us

**An order's number decides its place in line, not when the feed announces it.** At first, 10,565 plain executions (`E`) hit an order that we did not have first. Every one of those orders had a lower number than the order we had in front, but had been announced later, around 09:30. Queueing by order number removed all 10,565. The quiet hour we had tested on has no such orders, which is why it did not show.

### The executions that were not first in line

After that change, 5,740,103 executions (98.58%) hit the first order in line. The other 82,638 are all `C` messages, which carry their own price:

| Count | What they are |
|---|---|
| 82,345 | An order at the best price, traded at a better price than it showed: 82,078 by one cent, 267 by less |
| 293 | Trades at exactly the price of an opening, closing or reopening auction, within 1.2 ms of it |

An auction trades many orders at one price, so the second group is expected.

The first group looks like orders willing to trade at a better price than they show. They would then be ahead of orders that are first on the visible book. **That is our reading of the numbers.** The feed does not say so.

### Locked and crossed books

| Count | When |
|---|---|
| 8,007 | The stock was halted, paused or taking quotes only |
| 642 | Trading had just resumed after an auction, at most 1.2 ms earlier |

In the second group, the feed is still listing the auction's trades one by one, so the book briefly holds orders that have already traded. No book was locked or crossed at any other time. Some of these are Nasdaq's own test stocks, such as `ZWZZT`.

### The busiest minute on screen

The terminal showed SPY from 09:29:57 in headless Chrome at 1440 by 900, on an Apple M3. It held 60 frames a second at 1x, 10x and 100x, and no frame took longer than 16.8 ms. Each speed was measured for 10 to 15 seconds. Safari, Firefox and phones have not been tried.

### Not checked

- Only this one full day has been run.
- Auction messages are counted but not used, so auction volume is missing from the terminal.

## Getting the data

Files are at `https://emi.nasdaq.com/ITCH/Nasdaq%20ITCH/`. The smallest full day I found is `12302019.NASDAQ_ITCH50.gz`, at 3.5 GB.

The server was slow when I tested it, at about 90 KB/s. Use a download that can resume, and expect it to take most of a day. For quick checks we use a small slice, which covers only the quiet early hours.

Data files stay out of git.

## Build order

1. Workspace, CI and the parser, tested on the small slice.
2. Order book and its randomised tests.
3. Replay tool, state hash and priority check.
4. WebSocket service and live view.
5. Full-day run, benchmarks and a short write-up.
