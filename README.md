# Openbell

**A Nasdaq-style stock exchange core, built from scratch in Rust.**

Openbell takes in orders, matches buyers with sellers, publishes every change, and keeps running when a machine fails. It uses the message formats Nasdaq publishes, so it can be tested against real market data.

> **Status: stage 3 of 5 is finished.** Openbell runs its own exchange, as one program or as three copies that survive losing any one: bots send it orders, it matches them, and a trading terminal in the browser shows the market live. So far the three copies have only run on one computer. It can also read Nasdaq's ITCH 5.0 market data and play a recorded day back. People can log in and trade with play money.

[What works](#what-works-today) · [Quick start](#quick-start) · [Design](#design) · [Roadmap](#roadmap) · [Repository](#repository) · [Testing](#testing) · [Background](#background)

## The goal

Three promises, each of which has to be proven by a test before it is claimed here:

1. An acknowledged order is never lost.
2. No trade happens twice.
3. Every replica that reads the same messages reaches exactly the same state.

## What works today

| Feature | State |
|---|---|
| ITCH 5.0 parser: all 23 message types recognised, the 11 that drive the book and its reference data decoded | Working |
| Replay tool: rebuilds every stock's order book from a recorded file, reports anything that does not fit, checks that trades took the first order in line, and prints a hash of the books | Working, on a [full day of 268,744,780 messages](docs/stage-1-replay.md#the-full-day) |
| Order book for one stock: add, execute, cancel, delete, replace, best prices and depth | Working |
| Trading terminal in the browser: order book, price chart, depth heatmap and recent trades | Working, on our own exchange, a recorded file or simulated data |
| Market data service: sends the terminal our exchange's live feed, or plays a recorded file with pause, restart and 1x, 10x or 100x speed | Working |
| Exchange: takes orders over OUCH, saves each one before acting on it, matches them, moves cash and shares, and publishes an ITCH feed. After being killed it restarts from its log with the same state | Working |
| Trading bots: market makers and takers that log in over OUCH and trade five invented stocks with each other | Working, on that exchange |
| Web service: GitHub login, buying and selling, portfolios and keys for people's own bots | Working. Tests use the real exchange and a pretend GitHub |
| [Pages for people](docs/pages.md): front page, buying and selling, portfolio, bot key, and which of the three machines leads | Working in Chrome |
| New trading day at midnight, keeping people's money and shares | Works |
| [Raft rules](docs/raft.md): who leads and what is committed on three machines, with a simulator that kills, cuts off and damages them | Working |
| [Three copies of the exchange](docs/replication.md): if the leader is killed, another takes over and no confirmed order is lost | Working between three programs on one computer. In [1,000 kills at 100,000 orders a second](docs/benchmarks.md#killing-leaders-under-load) nothing was lost or repeated, and trading resumed in 0.5 seconds (median) and 1.5 at most. A leader that freezes instead takes about 3 seconds to replace. The bots, the web service and the market data service move to the new leader by themselves. Try it with `./scripts/market.sh --machines` and kill the leader |

Output from the first part of a real 2019 trading day:

```
A         70105
D         60048
E           186
...
decoded    386783 messages in 41.50ms, including decompression and book updates
last time  04:07:55
changes    149601 book changes, 9997 orders left
priority   186 of 186 executions first in line (100.00%)
           0 more at a better price than the order showed
           0 others
locked     0 changes left the best bid equal to the best ask
crossed    0 changes left the best bid above the best ask
stopped    0 changes left either while trading in the stock was stopped
state      a1b139e64e762e7a
warning    the file is cut off, so the day is incomplete
```

`A` is a new order, `D` is a deleted one and `E` is a trade. Most orders never trade, so an order book has to be fastest at adding and removing. The timing is from one run on a laptop.

**Speed:** splitting, parsing and applying a generated mix of messages takes about 100 ns a message on one core of an Apple M3, without decompression. [Benchmarks](docs/benchmarks.md) explains how that was measured and what it does not show. To run them:

```bash
cargo bench --workspace --bench '*' --locked
```

## Quick start

You need [Rust](https://rustup.rs). The right version is picked up from `rust-toolchain.toml`.

```bash
cargo test --workspace
```

To replay real data, download a sample file first. It is several gigabytes, and [data/README.md](data/README.md) has the command.

```bash
cargo run --release -p openbell-replay -- data/12302019.NASDAQ_ITCH50.gz
```

The program exits with an error if the file is incomplete, a message fails to decode, or a message does not fit the order book.

To start the exchange with seven bots trading on it:

```bash
./scripts/market.sh
```

It prints prices and trades every ten seconds until you press Ctrl-C. To [watch it in the browser](#watch-the-market), leave it running. The exchange takes orders on port 7900 and sends its feed on port 7901, on this computer only. The [code guide](docs/code-guide.md#the-bots) explains how the bots decide and how to run each part alone.

### Watch the market

To open the terminal you need [Node](https://nodejs.org) 22.12 or newer and [pnpm](https://pnpm.io). On its own it shows invented companies and prices.

```bash
pnpm --dir web install
```

```bash
pnpm --dir web dev
```

To show our own exchange, with `./scripts/market.sh` running in another window:

```bash
pnpm --dir web live
```

Then open `http://127.0.0.1:5173`. To log in and trade as well, [set up GitHub and a database](docs/pages.md#setting-up-logins) first.

To play a recorded file instead, stop `market.sh` and start the service:

```bash
cargo run --release -p openbell-marketdata -- data/12302019.NASDAQ_ITCH50.gz --from 09:30
```

Then, in a second window:

```bash
VITE_MARKET_SOURCE=replay pnpm --dir web dev
```

## Design

This is the target. So far one exchange runs as a single program, with bots trading on it. The replicas, ledger and surveillance do not exist.

```mermaid
flowchart TD
    T[Traders and bots] -->|OUCH| G[Order gateways]
    G --> S[Sequencer<br/>3 replicas, one leader]
    S --> E1[Matching engine<br/>primary]
    S --> E2[Matching engine<br/>standby]
    E1 --> M[Market data]
    M -->|ITCH| F[Feed subscribers]
    M -->|WebSocket| W[Live terminal]
    E1 --> L[Ledger]
    E1 --> V[Surveillance]
```

**The central idea:** the sequencer gives every order the next number, and everything else reads that one numbered stream. Programs that start empty, read the same stream and contain no randomness end up identical. Standby engines, crash recovery and replay all follow from that.

| Choice | Reason |
|---|---|
| Rust | No garbage collector pauses |
| Single-threaded matching | Same input, same result, with no locks |
| Integer prices and checked arithmetic | No rounding, no silent overflow |
| Our own replicated log | Order and replay without a separate message broker |
| Nasdaq's public formats | A real specification and real data to test against |

More detail: [architecture](docs/architecture.md).

## Roadmap

| Stage | Result | Done when |
|---|---|---|
| **1. Replay** (done) | A real Nasdaq day in a live terminal | The book rebuilds with no errors |
| **2. Exchange** (done) | Bots trade with each other | Replaying the log gives an identical state |
| **3. Unkillable** (done) | The leader can die under full load | Thousands of simulated crashes lose nothing |
| **4. Fast and big** | Published latency figures | Anyone can rerun the benchmark |
| **5. Full venue** | Auctions, surveillance, ledger | The ledger balances after every chaos run |

## Repository

```
crates/protocol/   wire formats, as a library
crates/client/     log in to a feed and follow it, as a library
crates/book/       order book for one stock, as a library
crates/engine/     matching, accounts and money, as a library
crates/raft/       who leads and what is committed on three machines, as a library
crates/sim/        three pretend machines that fail in every way we can think of
crates/sequencer/  the log that numbers and saves every message, as a library
bins/exchange/     the exchange itself
bins/bots/         trading bots and the load test
bins/replay/       reads recorded market data
bins/marketdata/   sends the live feed or a recorded file to the terminal
scripts/check.sh   every quality check in one command
web/               trading terminal, in TypeScript and React
fuzz/              generated input for the parsers
docs/              design, plans and lessons
data/              market data, never committed
```

Folders are added when they have working code in them.

| Document | What it covers |
|---|---|
| [Architecture](docs/architecture.md) | How the whole exchange fits together |
| [Stage 1](docs/stage-1-replay.md) | Replaying a recorded Nasdaq day |
| [Stage 2](docs/stage-2-exchange.md) | Design of the exchange |
| [Stage 2, people](docs/stage-2-people.md) | Design for login and trading for people |
| [Stage 3](docs/stage-3-unkillable.md) | Design of the three copies |
| [Stage 4](docs/stage-4-fast-and-big.md) | Design for speed and long days, being built |
| [Progress](docs/progress.md) | What is done, what is next and what is undecided |
| [Code guide](docs/code-guide.md) | A walk through the code for people newer to Rust |
| [Finance](docs/finance.md) | Trading terms in plain words |
| [Decisions](docs/decisions/README.md) | Why the big choices were made |
| [Testing](docs/testing.md) | Quality rules and every kind of test |
| [Benchmarks](docs/benchmarks.md) | How fast it is, how that was measured, and where the time goes |
| [Market data messages](docs/marketdata.md) | What the service and the terminal say to each other |
| [Lessons from version one](docs/lessons-from-v1.md) | The bugs that shaped this design |

## Testing

```bash
./scripts/check.sh
```

This checks formatting, lints, dead code, unused and vulnerable dependencies and broken links in the docs, and runs all tests. See [CONTRIBUTING.md](CONTRIBUTING.md) to set up. The terminal has its own checks, `pnpm --dir web check`. The parser is also tested with random input to make sure it never crashes, and the order book is compared with a slow, simple version after every one of a series of random actions.

## Background

Openbell replaces an earlier exchange of mine, built in Go as eight services. An audit showed it could match at the wrong price, trade cancelled orders and charge a buyer twice. Most of those bugs came from splitting one transaction across services, which is why Openbell starts from a single ordered stream. [The full list](docs/lessons-from-v1.md) is used as a set of tests to pass.

## Limits

- Openbell is a learning and engineering project. It is not a licensed exchange and handles no real money.
- It is not connected to or endorsed by Nasdaq. Nasdaq is a trademark of Nasdaq, Inc.
- Nasdaq's sample data is not included or redistributed.

## Licence

Available under either the [MIT](LICENSE-MIT) or [Apache 2.0](LICENSE-APACHE) licence, at your choice.
