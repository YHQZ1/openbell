# Benchmarks

How fast the [order book](code-guide.md#the-order-book) and the replay path are, [the exchange under load](#the-exchange-under-load), [three machines](#three-machines-under-load) and [killing their leader](#killing-leaders-under-load), [the live feed to viewers](#the-live-feed-to-viewers), and where the time goes. Measured on 1 January 2027, and three machines on 2 January. One change has been made because of these figures: [stocks are kept in a list](#stocks-in-a-list-instead-of-a-tree).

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

For the exchange under load and the bots, the same laptop was on mains power. A system process (`BTLEServer`) was using a whole core, and a large download was running, using little processor time. Load averages were about 2.5 before the load test and rose as high as 10 during it. During the later part of the 30-minute bot run, a stuck test process also used a core.

For the other benchmarks:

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

### A full day

The same tool on all 268,744,780 messages of 30 December 2019, on one core of the same M3 on mains power, **with other work running** and load averages of 4 to 9:

| | |
|---|---|
| Time, five runs | 66 to 102 seconds |
| Messages a second | 2.6 to 4.1 million |
| Peak memory | about 400 MB |

That includes decompression and book updates, and beats the stage 1 target of 1 million a second even in the slowest run. It is slower per message than the slice.

**Queueing by order number** came after the tables above. On the same busy machine, old and new code gave overlapping times for the full day (95 and 99 seconds against 70 and 102), and `mix/book` took 9.3 and 9.2 ms. So no cost showed, but a small one could hide in that noise. The tables have not been rerun on a quiet machine.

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

## The exchange under load

`openbell-load` starts the real exchange and sends it new orders [on a fixed timetable](code-guide.md#the-load-test). Each delay runs from when the order was due to when its "accepted" reply arrived, so it includes waiting for the disk.

```bash
cargo build --release -p openbell-exchange -p openbell-bots
```

```bash
./target/release/openbell-load --rates 1000,50000,200000,300000,400000 --clients 2,8,32 --seconds 5
```

### How to read them

- **These are not comparable with a real exchange.** The clients and the exchange share one laptop, talk over its loopback interface and compete for its cores. Disk syncs are [macOS full flushes](log-format.md#what-syncing-does).
- **Orders are all new orders**, on four stocks, priced within 5 cents of $100, 1 to 100 shares, half day and half immediate-or-cancel. There are no cancels or replacements, and in real markets most orders are cancelled.
- **Each run is 5 seconds on an empty log.** Nothing here shows what hours of load do. The exchange keeps every reply and feed message in memory; it held 531 MB partway through one 8-second run at 600,000 a second.
- **Kept up** means every order was answered and 99 in 100 within 100 ms.

### Results

The middle of three passes, on mains power. Delays are in milliseconds. "Sent late" is how far behind its own timetable the load test sent 99 in 100 orders, and the delays include it.

| Clients | Orders a second | Answered a second | Median | p99 | p99 lowest to highest | p99.9 | Max | Sent late p99 | Kept up |
|---|---|---|---|---|---|---|---|---|---|
| 2 | 1,000 | 998 | 5.6 | 6.7 | 6.6 to 6.7 | 12.6 | 14.7 | 0.97 | 3 of 3 |
| 2 | 50,000 | 49,978 | 3.6 | 6.0 | 5.9 to 6.0 | 10.3 | 11.2 | 0.02 | 3 of 3 |
| 2 | 200,000 | 199,863 | 3.3 | 7.5 | 7.5 to 7.7 | 16.0 | 18.6 | 0.03 | 3 of 3 |
| 2 | 300,000 | 299,868 | 4.6 | 17.3 | 9.3 to 19.0 | 23.0 | 25.5 | 0.07 | 3 of 3 |
| 2 | 400,000 | 398,021 | 5.5 | 148 | 128 to 308 | 151 | 153 | 60 | 0 of 3 |
| 8 | 1,000 | 998 | 6.3 | 9.6 | 9.3 to 9.7 | 14.6 | 15.7 | 3.9 | 3 of 3 |
| 8 | 50,000 | 49,970 | 4.3 | 6.1 | 6.0 to 6.1 | 11.7 | 15.4 | 0.07 | 3 of 3 |
| 8 | 200,000 | 199,849 | 3.5 | 9.6 | 8.8 to 9.9 | 20.4 | 30.0 | 0.10 | 3 of 3 |
| 8 | 300,000 | 299,804 | 4.0 | 17.5 | 16.8 to 25.1 | 42.3 | 50.4 | 0.22 | 3 of 3 |
| 8 | 400,000 | 399,619 | 125 | 373 | 162 to 694 | 409 | 418 | 47 | 0 of 3 |
| 32 | 1,000 | 999 | 8.5 | 15.3 | 15.2 to 15.7 | 17.2 | 20.3 | 10 | 3 of 3 |
| 32 | 50,000 | 49,978 | 3.0 | 6.3 | 6.3 to 6.3 | 12.4 | 16.3 | 0.31 | 3 of 3 |
| 32 | 200,000 | 199,814 | 3.8 | 10.9 | 10.0 to 10.9 | 22.4 | 34.4 | 0.18 | 3 of 3 |
| 32 | 300,000 | 299,785 | 4.9 | 30.3 | 27.8 to 189 | 54.8 | 133 | 1.0 | 2 of 3 |
| 32 | 400,000 | 379,386 | 194 | 761 | 471 to 1,014 | 851 | 914 | 1.7 | 0 of 3 |

Every order in every run was answered, and none was rejected. After each run the [checks](code-guide.md#the-load-test) passed: cash and shares balanced, and the feed rebuilt the engine's books.

- **Highest rate kept up in all three passes:** 300,000 a second with 2 or 8 clients, and 200,000 with 32.
- **Past that it falls behind.** In single runs of 600,000 and 800,000 a second it answered between 318,000 and 378,000 a second, and delays grew to several seconds.
- **At 1,000 a second the load test itself adds delay.** With 32 clients each one sleeps 32 ms between orders, and macOS wakes it up to 10 ms late.
- A separate pass of 10-second runs at 1,000 to 200,000 a second kept up at every point.

### Where the time goes

**Measured:** macOS `sample` watched the exchange for 4 seconds while 8 clients offered 600,000 a second. Of the engine thread's samples:

| Doing | Share |
|---|---|
| Waiting for the disk to confirm a batch (`fcntl`) | 76% |
| Matching (`Engine::apply`) | 12% |
| Encoding and storing replies and the feed | 6% |
| Everything else, including reading the clock and writing | 6% |

**Explanation:** a batch held at most 1,000 messages and the next cannot start until the disk confirms it, which at about [2.6 ms a sync](#appending-to-the-log) allows at most 385,000 a second. [Raising the limit](#bigger-batches) showed this to be part of the answer. The tables above were measured with the limit of 1,000.

## Three machines under load

The same load test against [three machines](replication.md), all on one laptop, sending to the leader. An order is confirmed only once two of the three have it on disk.

```bash
./target/release/openbell-load --machines 3 --rates 1000,50000,100000,125000,150000 --clients 2,8 --seconds 5
```

The middle of three passes, on mains power, columns as [above](#results). The one-machine rows were measured again on the same day, with the same command and `--machines 1`, taking turns with these.

| Machines | Clients | Orders a second | Answered a second | Median | p99 | p99 lowest to highest | p99.9 | Max | Sent late p99 | Kept up |
|---|---|---|---|---|---|---|---|---|---|---|
| 1 | 2 | 1,000 | 999 | 5.5 | 9.5 | 8.3 to 10.0 | 13.5 | 13.9 | 0.97 | 3 of 3 |
| 1 | 2 | 100,000 | 99,967 | 2.4 | 8.7 | 8.6 to 8.8 | 15.1 | 20.1 | 0.03 | 3 of 3 |
| 1 | 2 | 150,000 | 149,935 | 2.5 | 9.0 | 8.6 to 9.5 | 14.2 | 17.2 | 0.03 | 3 of 3 |
| 1 | 8 | 1,000 | 998 | 6.5 | 11.8 | 11.2 to 11.9 | 15.6 | 19.5 | 3.9 | 3 of 3 |
| 1 | 8 | 100,000 | 99,954 | 2.4 | 8.8 | 8.3 to 9.3 | 13.6 | 20.3 | 0.06 | 3 of 3 |
| 1 | 8 | 150,000 | 149,944 | 2.6 | 9.5 | 9.0 to 9.6 | 12.2 | 17.1 | 0.07 | 3 of 3 |
| 3 | 2 | 1,000 | 996 | 20.9 | 39.0 | 30.2 to 53.4 | 41.9 | 43.9 | 0.98 | 3 of 3 |
| 3 | 2 | 50,000 | 49,783 | 20.8 | 38.8 | 27.8 to 42.9 | 42.0 | 45.3 | 0.02 | 3 of 3 |
| 3 | 2 | 100,000 | 99,549 | 18.9 | 33.0 | 28.5 to 40.1 | 36.3 | 37.6 | 0.02 | 3 of 3 |
| 3 | 2 | 125,000 | 124,381 | 30.2 | 64.5 | 49.8 to 66.7 | 69.3 | 72.5 | 0.02 | 3 of 3 |
| 3 | 2 | 150,000 | 126,249 | 397 | 1,026 | 959 to 1,111 | 1,045 | 1,049 | 230 | 0 of 3 |
| 3 | 8 | 1,000 | 995 | 23.1 | 33.2 | 32.6 to 35.4 | 35.3 | 36.3 | 3.9 | 3 of 3 |
| 3 | 8 | 50,000 | 49,835 | 18.5 | 32.1 | 27.3 to 32.9 | 38.0 | 40.5 | 0.08 | 3 of 3 |
| 3 | 8 | 100,000 | 99,776 | 19.7 | 32.6 | 28.7 to 35.6 | 35.7 | 38.9 | 0.07 | 3 of 3 |
| 3 | 8 | 125,000 | 124,257 | 55.6 | 85.6 | 81.9 to 118 | 93.2 | 100 | 0.06 | 2 of 3 |
| 3 | 8 | 150,000 | 128,352 | 356 | 963 | 818 to 977 | 1,001 | 1,011 | 0.09 | 0 of 3 |

Every order was answered and every check passed.

- **Three machines confirm about 125,000 orders a second** here and no more than about 128,000. With 8 clients 125,000 was kept up in 2 passes of 3.
- **The exchange is the limit, not the load test**, which sends 150,000 a second to one machine without falling behind.
- **A confirmation takes about 20 ms, against 2.4 ms** on one machine. The three copies share one disk and one set of cores, so their syncs wait for each other. Separate computers would not share them, and would add a network.

## Bigger batches

The first change of [stage 4](stage-4-fast-and-big.md#1-bigger-batches). The code before it saves at most 1,000 orders in a batch, with 1,024 waiting for the engine. The code after it allows 4,000 of each.

### What each limit did

Found with a scratch copy that read the limits from its environment: three passes of 5 seconds, 8 clients, on battery.

| One machine | p99 at 300,000 a second, ms | Kept up at 400,000 |
|---|---|---|
| Neither changed | 101 to 145 | 0 of 3 |
| Batch 4,000 only | 39 to 64 | 0 of 3 |
| Queue 16,384 only | 70 to 183 | 0 of 3 |
| Both 2,000 | 14 to 24 | 0 of 3 |
| **Both 4,000** | **12 to 14** | **3 of 3** |
| Both 10,000 | 22 to 30 | 2 of 3 |
| Both 20,000 | 11 to 19 | 1 of 3 |

| Three machines | Kept up at 200,000 | Answered a second at 200,000 |
|---|---|---|
| Nothing changed | 0 of 3 | 129,000 to 134,000 |
| Unapplied messages allowed: 40,000, not 10,000 | 0 of 3 | 122,000 to 141,000 |
| Unsaved batches allowed: 4, not 2 | 0 of 3 | 130,000 to 136,000 |
| **Batch and queue 4,000** | **3 of 3** | 199,000 |
| Batch and queue 4,000, unapplied 40,000 | 2 of 3 | 198,000 to 199,000 |
| All four | 1 of 3 | 197,000 to 199,000 |

- **The batch limit was part of it and not all.** Neither it nor the queue helped much alone. A likely reason: with a queue of 1,024, the engine finds about that many waiting, whatever a batch may hold.
- **The other two limits were left alone.** Neither helped, and more unsaved batches made delays worse.

### Before and after

The two versions took turns on each command, three passes, 5 seconds a run, new orders only. The middle pass is shown, in milliseconds.

```bash
./target/release/openbell-load --machines 1 --rates 1000,100000,200000,300000,400000,500000 --clients 2,8 --seconds 5
```

```bash
./target/release/openbell-load --machines 3 --rates 1000,100000,125000,150000,200000,250000 --clients 2,8 --seconds 5
```

The Mac was on battery, with another copy of the exchange (three machines, bots and a viewer service) running, a system Bluetooth process holding about one core, and other apps open. It was slower for much of this than earlier the same day: the code before the change stopped near 82,000 a second on three machines with 2 clients, against about 125,000 [before](#three-machines-under-load). Compare the rows with each other, not with other tables.

| Machines | Clients | Orders a second | Code | Answered a second | Median | p99 | p99 lowest to highest | p99.9 | Max | Sent late p99 | Kept up |
|---|---|---|---|---|---|---|---|---|---|---|---|
| 1 | 2 | 1,000 | before | 998 | 6.7 | 11.1 | 9.1 to 11.8 | 16.5 | 19.9 | 0.97 | 3 of 3 |
| 1 | 2 | 1,000 | after | 999 | 6.7 | 12.0 | 8.8 to 12.1 | 17.9 | 20.3 | 0.98 | 3 of 3 |
| 1 | 2 | 100,000 | before | 99,864 | 6.2 | 12.3 | 6.0 to 12.8 | 18.3 | 21.3 | 0.03 | 3 of 3 |
| 1 | 2 | 100,000 | after | 99,891 | 6.2 | 11.8 | 6.1 to 12.2 | 18.0 | 20.4 | 0.03 | 3 of 3 |
| 1 | 2 | 200,000 | before | 199,818 | 6.7 | 26.0 | 10.2 to 26.8 | 32.8 | 37.1 | 0.03 | 3 of 3 |
| 1 | 2 | 200,000 | after | 199,768 | 6.4 | 13.5 | 12.3 to 13.5 | 22.4 | 25.2 | 0.03 | 3 of 3 |
| 1 | 2 | 300,000 | before | 191,196 | 1,363 | 2,826 | 23.1 to 2,971 | 2,860 | 2,864 | 2,456.00 | 1 of 3 |
| 1 | 2 | 300,000 | after | 299,632 | 8.0 | 17.3 | 12.1 to 18.5 | 28.3 | 32.3 | 1.02 | 3 of 3 |
| 1 | 2 | 400,000 | before | 193,416 | 2,710 | 5,283 | 827 to 5,421 | 5,342 | 5,345 | 5,056.16 | 0 of 3 |
| 1 | 2 | 400,000 | after | 399,487 | 8.9 | 22.4 | 20.4 to 25.4 | 33.0 | 34.5 | 10.15 | 3 of 3 |
| 1 | 2 | 500,000 | before | 195,135 | 3,912 | 7,734 | 2,303 to 7,757 | 7,811 | 7,815 | 7,455.78 | 0 of 3 |
| 1 | 2 | 500,000 | after | 499,111 | 10.0 | 30.3 | 23.4 to 30.5 | 35.0 | 37.1 | 13.65 | 3 of 3 |
| 1 | 8 | 1,000 | before | 998 | 6.3 | 10.9 | 10.7 to 13.7 | 14.4 | 16.1 | 3.91 | 3 of 3 |
| 1 | 8 | 1,000 | after | 998 | 5.4 | 12.8 | 10.8 to 16.8 | 18.4 | 22.4 | 3.98 | 3 of 3 |
| 1 | 8 | 100,000 | before | 99,940 | 3.3 | 6.5 | 6.4 to 12.6 | 11.1 | 14.8 | 0.07 | 3 of 3 |
| 1 | 8 | 100,000 | after | 99,929 | 3.8 | 6.5 | 6.4 to 12.1 | 12.7 | 17.3 | 0.08 | 3 of 3 |
| 1 | 8 | 200,000 | before | 199,859 | 4.1 | 34.6 | 22.2 to 46.5 | 58.6 | 75.6 | 0.72 | 3 of 3 |
| 1 | 8 | 200,000 | after | 199,846 | 4.0 | 9.8 | 7.7 to 26.4 | 20.1 | 26.1 | 0.10 | 3 of 3 |
| 1 | 8 | 300,000 | before | 299,690 | 7.3 | 167 | 91.7 to 4,007 | 184 | 192 | 0.49 | 1 of 3 |
| 1 | 8 | 300,000 | after | 299,622 | 5.2 | 18.7 | 12.8 to 36.6 | 38.8 | 50.3 | 1.37 | 3 of 3 |
| 1 | 8 | 400,000 | before | 347,927 | 543 | 1,324 | 841 to 6,213 | 1,358 | 1,397 | 920.82 | 0 of 3 |
| 1 | 8 | 400,000 | after | 399,179 | 8.3 | 161 | 84.9 to 223 | 250 | 263 | 44.77 | 1 of 3 |
| 1 | 8 | 500,000 | before | 303,698 | 1,727 | 3,380 | 2,860 to 8,994 | 3,397 | 3,404 | 2,900.61 | 0 of 3 |
| 1 | 8 | 500,000 | after | 496,169 | 16.3 | 223 | 194 to 339 | 253 | 264 | 89.04 | 0 of 3 |
| 1 | 32 | 300,000 | before | 299,641 | 19.8 | 220 | 154 to 3,524 | 389 | 438 | 1.58 | 0 of 3 |
| 1 | 32 | 300,000 | after | 299,661 | 5.7 | 55.1 | 23.7 to 216 | 67.8 | 90.3 | 1.82 | 2 of 3 |
| 1 | 32 | 400,000 | before | 300,103 | 855 | 2,182 | 2,131 to 6,206 | 2,515 | 2,556 | 569.72 | 0 of 3 |
| 1 | 32 | 400,000 | after | 398,848 | 23.3 | 536 | 328 to 588 | 679 | 729 | 57.94 | 0 of 3 |
| 3 | 2 | 1,000 | before | 991 | 37.1 | 57.9 | 47.2 to 96.0 | 65.9 | 67.9 | 0.97 | 3 of 3 |
| 3 | 2 | 1,000 | after | 995 | 45.9 | 65.0 | 39.1 to 88.3 | 68.3 | 72.3 | 0.97 | 3 of 3 |
| 3 | 2 | 100,000 | before | 82,756 | 504 | 1,072 | 63.5 to 1,165 | 1,080 | 1,085 | 436.02 | 1 of 3 |
| 3 | 2 | 100,000 | after | 99,387 | 30.4 | 49.1 | 31.3 to 119 | 52.2 | 52.9 | 0.02 | 2 of 3 |
| 3 | 2 | 125,000 | before | 82,626 | 1,296 | 2,567 | 115 to 2,598 | 2,583 | 2,588 | 1,636.84 | 0 of 3 |
| 3 | 2 | 125,000 | after | 124,282 | 31.0 | 46.0 | 32.3 to 62.9 | 52.1 | 54.6 | 0.02 | 3 of 3 |
| 3 | 2 | 150,000 | before | 82,295 | 2,066 | 4,083 | 476 to 4,144 | 4,115 | 4,121 | 3,160.58 | 0 of 3 |
| 3 | 2 | 150,000 | after | 149,105 | 34.9 | 55.9 | 46.0 to 80.6 | 59.9 | 61.6 | 0.02 | 3 of 3 |
| 3 | 2 | 200,000 | before | 82,216 | 3,612 | 7,113 | 3,003 to 7,181 | 7,166 | 7,171 | 6,461.63 | 0 of 3 |
| 3 | 2 | 200,000 | after | 198,894 | 30.8 | 49.5 | 44.9 to 66.9 | 54.2 | 56.8 | 0.03 | 3 of 3 |
| 3 | 2 | 250,000 | before | 82,052 | 5,116 | 10,179 | 5,051 to 10,218 | 10,233 | 10,240 | 9,381.93 | 0 of 3 |
| 3 | 2 | 250,000 | after | 248,549 | 23.6 | 59.0 | 50.5 to 116 | 62.9 | 66.6 | 1.77 | 2 of 3 |
| 3 | 8 | 1,000 | before | 990 | 36.4 | 65.6 | 65.0 to 80.2 | 73.4 | 78.4 | 4.38 | 3 of 3 |
| 3 | 8 | 1,000 | after | 988 | 27.5 | 91.2 | 58.0 to 131 | 95.7 | 97.1 | 3.55 | 2 of 3 |
| 3 | 8 | 100,000 | before | 99,156 | 49.9 | 75.1 | 39.0 to 1,189 | 78.9 | 81.2 | 0.09 | 2 of 3 |
| 3 | 8 | 100,000 | after | 99,622 | 17.9 | 32.2 | 28.1 to 61.1 | 45.5 | 50.5 | 0.09 | 3 of 3 |
| 3 | 8 | 125,000 | before | 123,964 | 48.9 | 202 | 34.4 to 2,774 | 243 | 254 | 29.01 | 1 of 3 |
| 3 | 8 | 125,000 | after | 124,451 | 23.2 | 47.0 | 44.5 to 51.8 | 55.7 | 58.9 | 0.11 | 3 of 3 |
| 3 | 8 | 150,000 | before | 131,597 | 341 | 810 | 786 to 4,217 | 845 | 855 | 0.13 | 0 of 3 |
| 3 | 8 | 150,000 | after | 149,411 | 21.6 | 42.5 | 42.3 to 67.5 | 48.1 | 52.0 | 0.14 | 3 of 3 |
| 3 | 8 | 200,000 | before | 127,891 | 1,306 | 2,992 | 2,892 to 7,189 | 3,060 | 3,072 | 1,325.58 | 0 of 3 |
| 3 | 8 | 200,000 | after | 199,015 | 20.8 | 58.9 | 41.1 to 196 | 81.2 | 98.5 | 0.22 | 2 of 3 |
| 3 | 8 | 250,000 | before | 124,866 | 2,378 | 5,056 | 4,946 to 10,070 | 5,136 | 5,146 | 3,372.18 | 0 of 3 |
| 3 | 8 | 250,000 | after | 248,504 | 29.5 | 263 | 257 to 560 | 295 | 321 | 19.68 | 0 of 3 |

Every order in every run was answered and every check passed.

- **One machine** keeps up with 500,000 a second with 2 clients and 300,000 with 8, in all three passes. Before: 200,000 with either.
- **Three machines** keep up with 200,000 a second with 2 clients and 150,000 with 8, in all three passes. Before, 1,000 and 50,000 were the only rates kept up every time with 2 clients.
- **At 100,000 a second p99 is no worse**: 11.8 ms against 12.3 with 2 clients and 6.5 against 6.5 with 8 on one machine. On three machines, over these passes and four more at that rate, the middle p99 was 49 ms against 64 with 2 clients and 32 against 55 with 8.
- **At 1,000 a second the table shows three machines slower after the change.** That was the order of running: 32 more runs with the order swapped each time gave a median of 20.1 ms after and 19.1 before, and p99 34 and 32. Neither limit is ever reached at that rate.
- **50,000 a second** was also run and was kept up by both.

### What limits it now

`sample` watched one machine for 4 seconds while it answered about 680,000 a second, in a run of 700,000. Of the engine thread's samples: matching (`Engine::apply`) 53%, waiting for the disk 34%, handing replies to the streams 7%, the rest 6%. Before the change, at a lower load, the disk was 76% and matching 12%.

## Killing leaders under load

The [kill test](testing.md#killing-leaders-under-load) at **100,000 orders a second from 4 clients**, about 80% of what three machines confirm here, which leaves room for a machine to catch up. One laptop, an Apple M-series with 8 cores, on mains power.

1,000 leader kills and 332 follower kills, in four parts of 250 leader kills with seeds 20270103 to 20270106, over one hour. To run one part:

```bash
OPENBELL_CLUSTER_KILLS=250 OPENBELL_CLUSTER_RATE=100000 OPENBELL_CRASH_SEED=20270103 cargo test --release -p openbell-exchange --test suite leaders_killed -- --nocapture > part1.log
```

The [testing page](testing.md#killing-leaders-under-load) says what is checked, what the times mean and how to join parts.

**Nothing was lost or doubled.** 265,285,679 orders went through 168 fresh clusters. Every check after every round passed, and each cluster's three logs replayed to one fingerprint.

| Milliseconds | Fastest | Median | 99 in 100 under | Slowest |
|---|---|---|---|---|
| **Takeover**, 1,000 | 350 | 505 | 992 | 1,496 |
| Of that, until every client was logged in again | 314 | 422 | 834 | 1,209 |
| Killed leader catching up, 1,000 | 122 | 240 | 653 | 4,903 |
| Killed follower catching up, 332 | 802 | 1,173 | 1,744 | 1,839 |
| Longest wait between replies, a follower dead, 332 | 9.5 | 17.6 | 42 | 55 |
| Longest wait between replies, all three alive, 332 | 9.2 | 12.0 | 19 | 19 |

- **No takeover reached 2 seconds.** 10 of the 1,000 took over 1 second.
- **Most of a takeover is the election.** A follower waits 300 to 600 ms of silence before it [stands](raft.md).
- **A dead follower costs almost nothing.** It is away for at least a second in these rounds, so it has more to catch up than a killed leader.
- A catch-up time runs from starting the program to its log reaching the length the leader's had 20 ms earlier. The test now compares with the other follower instead.
- One catch-up took 4.9 seconds. What it waited for was not found.

**The 10 takeovers over a second**, from the clients' own times and the machines' notices:

| How many | Every client logged in to the new leader | Then, until trading resumed |
|---|---|---|
| 6 | 0.85 to 1.21 s after the kill | 41 to 505 ms more |
| 4 | 0.51 to 0.58 s after the kill | 481 to 625 ms more |

- **A late login followed a late leader.** In each of the 10 the new leader printed that it was leading just before the clients were in.
- **In the 6 late ones the term had risen by more than one for the kill.** A term is Raft's count of elections, so a first election probably chose nobody and a second wait followed. The machines print nothing about a failed election, so this is read from the numbers. One of the other 4 also shows a higher term, which this reading does not explain.
- **The second part is the backlog.** A takeover is only counted once an order sent after the kill is accepted, and the orders without an answer go first. That took 55 ms in the median takeover. Why it took about half a second in some was not found.

**Run again with [batches of 4,000](#bigger-batches), this time on battery:** 60 leader kills at 100,000 a second (seed 20270201) and 24 at 160,000 (seed 20270202), with 19 and 7 follower kills. Every check passed. The slowest takeover was 849 ms and 1,157 ms, and every killed machine caught up within 2.4 seconds.

### What these figures do not show

- **One computer and one disk.** No network delay or loss between the machines, and no second drive.
- **No power failure**, and no machine frozen or cut off under this load.
- The Mac was not otherwise idle: a system Bluetooth process held about one core at the start, and another copy of the exchange sat idle.
- New orders only, as [above](#how-to-read-them), and a fresh day for each cluster of at most 8 rounds. A day of hours of load has [more to replay and hold](#how-to-read-them).

## The bots over 30 minutes

The seven bots of [`market.json`](../bins/bots/market.json) ran against the exchange for 30 minutes, sampling the books ten times a second.

| | |
|---|---|
| Requests sent, and rejected | 197,238, and 0 |
| Trades | 66,987, about 37 a second |
| Samples where a book lacked bids or asks | 0 of about 18,000 for each stock |
| Widest spread seen | 10 cents |
| Furthest a last price got from its stock's starting price | 7%, on the cheapest stock |
| Fewest price levels on a side | 3 |
| Lowest cash of a taker, of $10,000,000 | $9,042,646 |
| Shares of one stock held by a taker, of 10,000 at the start | 6,520 to 13,490 |
| Log size at the end | 11.5 MB |

Takers pay the spread on every trade, so their play money would run out in the end. This run does not show how long that takes. The exchange was not restarted during it; [tests](testing.md#tests-for-the-bots) do that.

## The live feed to viewers

How long a change takes to get from the exchange to a viewer of the [market data service](code-guide.md#live-mode), and how many viewers it serves before it falls behind.

```bash
cargo test --release -p openbell-marketdata --test measure -- --ignored --nocapture
```

Set `OPENBELL_BUSY=1` for the busy market, and `OPENBELL_VIEWERS=1,64,256` to choose the counts.

### How it is measured

[measure.rs](../bins/marketdata/tests/measure.rs) starts the real exchange and the seven bots, runs the service inside the test, and connects the viewers over real WebSockets, each watching one of the five stocks. For each count it waits 3 seconds and then measures for 10.

The delay of a trade is the time from when a second feed client, logged in straight to the exchange, receives it to when a viewer receives the update that carries it. So it is what the service adds to the feed. It does not include the exchange's own work and disk sync, which [the load test](#results) measures. Trades are timed at about 16 of the viewers.

In the **busy** market an extra account also adds and cancels an order every 4 ms or so, so that every stock's book changes all the time. That pushes each viewer towards the limit of one update every 16.7 ms.

### Results

One run of each, on the laptop [above](#the-machine), on mains power. The viewers ran on the same machine as the service and took a share of it. Load averages were 5 to 15.

| Viewers | Bots only: updates a second each | p50 ms | p99 ms | Busy: updates a second each | p50 ms | p99 ms |
|---|---|---|---|---|---|---|
| 1 | 10 | 4.7 | 18 | 43 | 13.0 | 15 |
| 64 | 9 | 7.8 | 17 | 43 | 7.8 | 16 |
| 256 | 9 | 7.9 | 17 | 44 | 8.9 | 16 |
| 1,024 | 9 | 8.6 | 17 | 44 | 8.1 | 16 |
| 2,048 | 9 | 12.3 | 30 | 44 | 8.4 | 17 |
| 4,096 | 9 | 14.8 | 36 | 40 | 10.2 | 24 |
| 6,144 | 9 | 17.0 | 57 | 27 | 76.7 | 131 |

- **Most of the delay is the wait for a viewer's next tick.** Each connection is served about 60 times a second, so a change waits between 0 and 17 ms.
- **It kept up with 4,096 viewers and fell behind at 6,144** in the busy market: viewers got 27 updates a second in place of about 44, about 170,000 messages a second in all. A viewer who falls behind gets fewer, larger updates, never a growing queue.
- **The service accepts 1,024 viewers**, well inside what was measured. A viewer past that is told it is busy.
- **Not measured:** viewers across a real network, slow links, or memory used per viewer.

## What these numbers do not show

- **No tail latency worth quoting.** A laptop running macOS cannot keep a program on one core or keep other work off it, so the slowest 1 in 1,000 measures the machine as much as the code. The load test reports it, but figures to rely on wait for Linux in stage 4.
- **Only one full day,** and not on a quiet machine.
- **Not real traffic.** The mix copies the counts of each kind, not which orders real traders cancel, how prices move or how messages bunch together.
- **No network.** The benchmarks of the book and the replay path run as fast as they can on one thread, and the load test never leaves the laptop.
