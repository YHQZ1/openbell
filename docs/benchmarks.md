# Benchmarks

How fast the [order book](code-guide.md#the-order-book) and the replay path are, and where the time goes. Measured on 1 January 2027. One change has been made because of these figures: [stocks are kept in a list](#stocks-in-a-list-instead-of-a-tree).

## Running them

```bash
cargo bench --workspace --bench '*' --locked
```

After the build, one run takes under a minute. Run it on mains power with little else running. `./scripts/check.sh` runs every benchmark once without timing it, so they cannot stop working unnoticed. No build fails on a timing.

## What is measured

### One book

[crates/book/benches/book.rs](../crates/book/benches/book.rs) times single actions on one book, at two sizes:

| | Small | Large |
|---|---|---|
| Price levels on each side | 100 | 10,000 |
| Orders at each of those levels | 10 | 20 |
| Orders in the one long queue, at the best bid | 1,000 | 100,000 |

Actions are timed in batches of 64, and the book is put back between batches without being timed. `best_bid_and_ask` is timed one call at a time. Each figure is an average, not the time of any one call.

The three delete cases take 64 orders from the front, middle or back of the long queue. `add_at_new_price` makes a new price level, and `add_at_existing_price` joins one.

### A mix of messages

[bins/replay/benches/replay.rs](../bins/replay/benches/replay.rs) generates 149,601 ITCH messages from a fixed seed. The counts of each kind are those of the book changes in the first part of 30 July 2019:

| Add | Delete | Partial cancel | Replace | Execution |
|---|---|---|---|---|
| 70,132 | 60,048 | 13,198 | 6,037 | 186 |

The rest is invented:

- 1,600 stocks, with 100 of them taking at least 85% of new orders.
- Prices within 20 cents of each stock's middle price, so books never cross.
- Deletes, cancels and replaces pick any waiting order with equal chance.
- Executions hit the first order in line.

Before timing, it checks that the replay library refuses none of the messages.

| Benchmark | What it does |
|---|---|
| `mix/parse` | Parses each message |
| `mix/book` | Applies already parsed messages to one book per stock |
| `mix/market` | The same through the replay library, which adds finding the stock and the [replay checks](stage-1-replay.md#replay-checks-first-version) |
| `mix/frames_parse_market` | Splits the bytes into messages, parses them and applies them through the replay library |

There is no decompression and no file reading in any of them. The state hash is not computed.

### Appending to the log

[crates/sequencer/benches/append.rs](../crates/sequencer/benches/append.rs) appends one batch after another to a real file in a temporary folder and waits for each to be confirmed. Every entry is 48 bytes, and a batch holds 1, 10, 100 or 1,000 of them. Creating the file is not timed.

## The machine

| | |
|---|---|
| Computer | Laptop with an Apple M3 (4 performance and 4 efficiency cores) and 16 GB of memory |
| System | macOS 26.6.2, on mains power |
| Compiler | Rust 1.101.0, release settings from `Cargo.toml` |
| Other load | One system process (`BTLEServer`) was using a whole core. Load averages were 2 to 4 |

## Results

Each figure is the middle one of three full runs. The range shows the lowest and highest.

### One book, nanoseconds per action

| Action | Small | Range | Large | Range |
|---|---|---|---|---|
| Add at an existing price | 44 | 44 to 47 | 79 | 79 to 82 |
| Add at a new price | 40 | 39 to 41 | 97 | 97 to 104 |
| Delete from the front | 36 | 32 to 36 | 67 | 67 to 68 |
| Delete from the middle | 36 | 31 to 36 | 55 | 54 to 55 |
| Delete from the back | 32 | 32 to 32 | 40 | 39 to 40 |
| Reduce | 52 | 51 to 52 | 219 | 218 to 219 |
| Replace | 118 | 117 to 118 | 331 | 331 to 333 |
| Best bid and ask | 1.7 | 1.7 to 1.9 | 3.6 | 3.6 to 3.6 |

### The mix

| Benchmark | Milliseconds | Range | Nanoseconds per message | Million messages a second |
|---|---|---|---|---|
| `mix/parse` | 1.43 | 1.43 to 1.44 | 10 | 105 |
| `mix/book` | 9.19 | 9.12 to 9.23 | 61 | 16.3 |
| `mix/market` | 9.82 | 9.75 to 10.48 | 66 | 15.2 |
| `mix/frames_parse_market` | 11.44 | 11.28 to 12.79 | 76 | 13.1 |

These figures are from after the stocks moved into a list. The [one book](#one-book-nanoseconds-per-action) table was not rerun, because that code did not change.

An earlier set of three runs, on battery at 9% charge and with more load, was slower and varied much more. For example, `mix/market` took 15.7 ms and a large reduce 303 ns.

### The replay tool on the real slice

```bash
cargo run --release -p openbell-replay -- data/07302019-slice.gz
```

Over 15 runs, the time it reports for 386,783 messages was 36.5 ms in the middle, 36.3 at best and 37.6 at worst. That is about 10.6 million messages a second, including decompression and book updates. The slice exists only on the owner's machine.

### Appending to the log

Measured on the same machine and day, but **on battery** at 82% charge, with load averages of 5 to 7 and `BTLEServer` again using a whole core. The figures are the middle one of three runs, with the lowest and highest.

| Entries in a batch | Milliseconds a batch | Range | Entries a second |
|---|---|---|---|
| 1 | 2.7 | 2.4 to 2.7 | 370 |
| 10 | 2.6 | 2.6 to 2.6 | 3,800 |
| 100 | 2.7 | 2.7 to 2.8 | 37,000 |
| 1,000 | 2.6 | 2.6 to 2.8 | 380,000 |

- **The time is almost all waiting for the disk.** A batch of 1,000 entries takes about as long as a batch of one, so [writing in batches](stage-2-exchange.md#the-log) is what gives throughput.
- **These are macOS figures.** Each sync there [empties the drive's cache](log-format.md#what-syncing-does). Linux and a server drive will differ, and have not been measured.

## Where the time goes

### Measured

**On the real slice.** A temporary program read the slice 30 times for each row, doing one more step each time. This was measured before the stocks moved into a list, so the last step now costs less:

| Steps | Middle time | Added by the last step |
|---|---|---|
| Decompress | 23.3 ms | 23.3 ms |
| and split into messages | 25.6 ms | 2.3 ms |
| and parse | 26.9 ms | 1.2 ms |
| and apply to the books, with checks | 39.4 ms | 12.5 ms |

**On the mix.** macOS `sample` watched `mix/frames_parse_market` for four seconds. Share of samples by the function running at that moment, which includes whatever the compiler merged into it:

| Function | Share |
|---|---|
| `Book::delete` | 35% |
| `Book::add` | 21% |
| `memmove` (copying memory) | 14% |
| `Market::apply`, with finding the stock | 8% |
| `itch::parse` | 7% |
| Everything else | 15% |

To repeat it, start the benchmark, then run `sample` on its process:

```bash
cargo bench -p openbell-replay --bench replay -- --profile-time 10 mix/frames_parse_market
```

Then, in a second terminal:

```bash
sample replay- 4
```

### Explanations

These fit the numbers but were not measured directly, except where an [experiment](#experiments) below tests them.

- **Decompression is the largest cost on the real file**, more than everything we wrote put together.
- **Queue length does not drive delete cost.** The large queue is 100 times longer, and a delete costs at most twice as much. Searching or shifting the queue would cost far more.
- **The large book is slower mainly because its data does not fit in the processor's cache.** Reduce and replace pick orders all over the book, so most of them are fetched from main memory.
- **Delete from the back looks cheapest because it deletes the same 64 orders every time**, so they stay in the cache. It does not show that position in the queue matters.
- **Finding the stock used to be much of `Market::apply`.** With the stocks in a `BTreeMap` it had 32% of samples, and with a list it has 8%.

## Experiments

Each was a temporary change in a copy of the code, measured against an unchanged copy in the same session, then thrown away. **Only the list of stocks was later made in the code.** Large-book figures varied by up to 25% between these runs, so treat small differences there as noise. The mix varied by 6% or less.

### A faster hasher for finding orders

`Book::positions` uses the standard library's default hasher. The change was its type, to `HashMap<u64, usize, S>`, with `S` from `rustc-hash` 2 (`FxBuildHasher`) or `foldhash` 0.2 (`fast::RandomState`).

| Benchmark (middle of three) | Now | `rustc-hash` | `foldhash` |
|---|---|---|---|
| Small: add at an existing price | 45 ns | 28 ns | 38 ns |
| Small: reduce | 51 ns | 40 ns | 40 ns |
| Small: replace | 120 ns | 86 ns | 91 ns |
| Large: add at an existing price | 81 ns | 64 ns | 77 ns |
| Large: reduce | 251 ns | 236 ns | 235 ns |
| Large: replace | 376 ns | 328 ns | 339 ns |
| `mix/book` | 9.70 ms | 7.65 ms | 8.00 ms |
| `mix/frames_parse_market` | 15.40 ms | 13.67 ms | 14.00 ms |
| Replay tool on the slice (middle of 15) | 40.1 ms | 38.4 ms | 38.8 ms |

The default hasher is built to resist input chosen to make lookups slow. `rustc-hash` uses no random seed by default, so it gives up that protection. `foldhash` keeps a random seed but promises less than the default.

### Stocks in a list instead of a tree

`Market` kept its stocks in a `BTreeMap` keyed by `locate`. The change was a `Vec` indexed by `locate`, which still visits stocks in `locate` order.

| Benchmark (middle of three) | Tree | `Vec` |
|---|---|---|
| `mix/market` | 13.74 ms | 9.75 ms |
| `mix/frames_parse_market` | 15.01 ms | 11.22 ms |
| Replay tool on the slice (middle of 15) | 40.1 ms | 36.4 ms |

**Now in the code.** In one session before and after the real change, `mix/market` went from 13.78 to 9.82 ms, `mix/frames_parse_market` from 14.86 to 11.44 ms, and the replay tool on the slice from 40.1 to 36.5 ms. The replay tool's output was otherwise the same, including the state hash. The hasher experiment above was run with the tree.

Every changed copy in these two experiments gave the same state hash on the real slice, `a1b139e64e762e7a`. The two were not tried together.

### No locked and crossed check

Removing the comparison of best bid and best ask after each change took `mix/market` from 14.26 to 13.68 ms, about 4%. The check is cheap.

## What these numbers do not show

- **No tail latency.** A laptop running macOS cannot keep a program on one core or keep other work off it, so the slowest 1 in 1,000 would measure the machine more than the code. Those figures wait for Linux in stage 4.
- **No full day.** The slice ends at 04:07, before normal trading, and its books are small. The stage 1 speed target is still to be checked on a full day.
- **Not real traffic.** The mix copies the counts of each kind, not which orders real traders cancel, how prices move or how messages bunch together.
- **No speed under a live load.** Everything runs as fast as it can on one thread, with no network and no waiting clients.
