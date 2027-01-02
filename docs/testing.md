# Quality rules and testing

## Rules

Run this before every commit. CI runs the same script.

```bash
./scripts/check.sh
```

It needs two tools, installed once:

```bash
cargo install --locked cargo-machete@0.10.1 cargo-deny@0.22.3
```

| Rule | Enforced by |
|---|---|
| Formatted | `cargo fmt` |
| No comments in Rust code | A search in the script |
| No lint warnings, no dead code | `clippy` with warnings as errors |
| No unused dependencies | `cargo-machete` |
| No known vulnerabilities, withdrawn versions or unexpected licences | `cargo-deny` |
| The terminal is formatted, linted, type-checked and tested | `pnpm --dir web check` |
| Dependencies stay up to date | Dependabot, weekly |
| No broken links between docs | `scripts/check-links.sh` |
| All tests pass | `cargo test` |
| Benchmarks still run | `cargo test`, which runs each once without timing it |

**One gap:** the compiler cannot tell when a *public* function is unused, because another crate might call it. We check for that in review.

**No comments means names and types carry the meaning.** Reasons and design choices go in `docs/`.

## Kinds of tests

A test is added together with the code it covers, never as an empty placeholder.

| Kind | Question it answers | Where it lives | Now | Next |
|---|---|---|---|---|
| **Unit** | Does this small piece work? | Beside the code | Framing, order book, hash | Every new crate |
| **Integration** | Does a crate or program work from the outside? | `tests/` in each crate | Parser, order book, matching engine, replay program, market data service | Every new crate |
| **Property** | Does it hold for any input? | `tests/`, with `proptest` | Parser never panics, book and matching engine match simple, slow versions | Every new crate |
| **Fuzz** | Can hostile input break it? | `fuzz/` | Every decoder: ITCH, OUCH, SoupBinTCP and the frame reader | Every new decoder |
| **Regression** | Did an old bug return? | Beside the related tests | Price priority, cancelled orders, partial fills, and the engine's [lessons](lessons-from-v1.md) | Every bug we fix, plus each remaining bug in [lessons-from-v1](lessons-from-v1.md) |
| **Replay** | Same input, same result? | `tests/` in `bins/replay` and `crates/engine` | State hash and engine fingerprint, each with a value pinned. A [full day](stage-1-replay.md#the-full-day), run by hand | Every change to the book or the parser |
| **End-to-end** | Does an order travel through the whole system? | `tests/` in each program | A recorded file through the real service to a WebSocket client, orders through the real exchange, and bots trading on it | The terminal on our exchange |
| **Load** | How does it behave under heavy traffic? | `bins/bots`, `benches/` in each crate | [Order book and replay benchmarks](benchmarks.md), and [the exchange under load](benchmarks.md#the-exchange-under-load) | Linux in stage 4 |
| **Crash and chaos** | Is anything lost when machines fail? | `crates/sim`, `tests/` | [The log](#crash-tests-for-the-log), [the exchange](#crash-tests-for-the-exchange), and [three simulated machines](raft.md#the-simulator) | Three real programs |

## Crash tests for the log

| Test | What it does | What it does not show |
|---|---|---|
| `tests/crash/` | A pretend disk in memory. At a power failure it keeps what was synced, and keeps, loses or tears the rest in any order. Any write, sync, truncate, rename or folder sync can fail | It shows what the code does if disks behave as it assumes. It does not test a real drive or file system |
| `tests/process.rs` | Starts a real writer and kills it with `SIGKILL` at a random moment | **Not a power failure.** The operating system still finishes the writes, so a missing sync would pass |
| `tests/damage.rs` | Cuts a real file at every byte and flips every bit | Only a small log with one bit changed at a time |
| `tests/ballot.rs`, `tests/upgrade.rs` | Do the same to a ballot and to a version 1 log | The same |

All are in `crates/sequencer`. `tests/crash/` compares the log with a simple list of batches in memory, through appends, saves, removals, reopening and failures. It also fails every step of removing, saving a ballot and upgrading a version 1 file.

For a longer random run:

```bash
PROPTEST_CASES=200000 OPENBELL_KILL_ROUNDS=600 cargo test -p openbell-sequencer --release --tests
```

## Crash tests for the exchange

`bins/exchange/tests/suite/crash.rs` starts the real program, has three clients send random orders without waiting, and kills it with `SIGKILL` at a random moment. Some kills land during start-up. Then it restarts it and checks:

- Every reply and feed message a client received is sent again, byte for byte.
- A client that resumes from its next number misses nothing and hears nothing twice.
- The fingerprint after each message is the same after every restart.
- Clients resend recent requests, and none is carried out twice.
- Cash and shares add up to the deposits, and the feed rebuilds the engine's books.

**It is not a power failure.** As with the log, a missing sync would pass. `failures.rs` covers that side: it holds a sync open and checks that nothing is sent.

The normal run kills six times. For a longer run, and to repeat one with the seed it printed:

```bash
OPENBELL_CRASH_ROUNDS=1500 cargo test --release -p openbell-exchange --test suite killing -- --nocapture
```

Set `OPENBELL_CRASH_SEED` to reuse a seed. It repeats the orders, but not the exact moments of the kills.

## Large batches and older logs

- **A full batch of the longest message** fits in the log and in one frame between machines, and is read back whole.
- **A log with batches of 10,000 messages** replays on one machine to the same state. No exchange writes batches that large, so a future limit has room.
- **A log written by version 0.3.0**, kept in `bins/exchange/tests/fixtures/`, replays to the state that version printed. It holds 300 orders from two accounts.
- **What is waiting goes into as few batches as can hold it**, on one machine and on three, and a lone order is saved at once.

## Tests for three machines

- `bins/exchange/src/cluster/tests.rs` drives the core thread alone, with a pretend second machine, a disk that answers when told and a clock moved by hand. One test for each rule.
- `bins/exchange/tests/suite/cluster.rs` runs the real program three times over, with kills, `SIGSTOP`, lost folders, cut logs and midnight. One test runs three in one process with a failing disk. Its machines must know each other's ports before they start, so the test picks ports between 20,000 and 32,000. Linux gives ports from 32,768 up to other connections, and one of those could already be taken.
- `wire.rs` checks the frames between machines.
- The status port is tested in both files above, and `/api/machines` on three real machines in `bins/web/tests/suite/cluster.rs`.

As above, **none of it is a power failure**, and all three machines run on one computer, so the network never splits or delays. The [simulator](raft.md) covers those for the rules, not for the driver.

### Killing leaders under load

`bins/exchange/tests/suite/kills.rs`. Several clients send new orders to three real programs on a fixed timetable, and the leader gets `SIGKILL` at a random moment. Each client finds the new leader, sends again what had no answer, with the same numbers, and its last 3 answered orders too, then carries on at the same rate. The killed machine is started again and must catch up, with the load still running, before the next kill: its log must become as long as the other follower's was a moment earlier. Every fourth round kills a follower instead.

A kill waits until every client has had 50 more orders accepted, and so does the end of a round with a follower dead. A slow computer makes the test slower, not emptier.

After every round, for each client:

- The numbers of the accepted orders run 1, 2, 3 and so on as they are heard, so none is lost and none happens twice.
- What it heard is, byte for byte and in order, what the leader's stream holds, and it was told of every accepted order there.
- All three programs are still running. A machine whose [fingerprint differs](replication.md#comparing-copies) from the leader's stops.

Only what is new since the round before is read, and a fresh cluster is started every 8 rounds, so a round costs the same late in the run as early. When a cluster ends, the three logs are replayed and must give one fingerprint.

The **takeover time** runs from the kill to the moment every client has an accepted reply for an order it had not sent before the kill. It is the slowest client's, and includes sending the backlog again.

The normal run kills the leader 4 times at 2,000 orders a second. The long run used for [the published figures](benchmarks.md#killing-leaders-under-load):

```bash
OPENBELL_CLUSTER_KILLS=1000 OPENBELL_CLUSTER_RATE=100000 cargo test --release -p openbell-exchange --test suite leaders_killed -- --nocapture > kills.log
```

It fails at the first thing lost, doubled or different, or if a returned machine has not caught up in 30 seconds, and at the end if 99 takeovers in 100 are not under 2 seconds. Without the leader [resting for a follower](replication.md#letting-a-follower-catch-up), it fails in the first rounds at 2,000 and at 100,000 orders a second.

| Setting | Meaning | Normal |
|---|---|---|
| `OPENBELL_CLUSTER_KILLS` | Leader kills | 4 |
| `OPENBELL_CLUSTER_RATE` | Orders a second, all clients together | 2,000 |
| `OPENBELL_CLUSTER_CLIENTS` | Clients | 4 |
| `OPENBELL_CRASH_SEED` | Seed for the moments and the followers chosen. Printed at the start | From the clock |

A seed repeats the choices, not the timing of the machines, so a failure may not repeat.

**Running it in parts.** Give each part its own seed and log. Every round prints a line: `round leader` with the takeover, the time until every client was logged in again and the time to catch up, or `round follower` with the longest wait between two replies with a follower dead, the same with all three alive, and the catch-up. All are in microseconds. This joins the takeovers of any number of parts:

```bash
cat part*.log | awk '/^round leader/ {print $3}' | sort -n | awk '{t[NR]=$1} END {print NR, "takeovers: fastest", t[1], "median", t[int((NR+1)/2)], "p99", t[int((NR*99+99)/100)], "slowest", t[NR]}'
```

#### What it does not show

- **No power failure.** A killed program loses nothing it had handed to the system. So a leader that answered before two disks held an order is caught only sometimes: planted as a fault, it failed 2 runs of 3. The core thread's own tests fail on it every time.
- **One computer and one disk.** The three copies share one drive, there is no network between them, and the clients compete with them for the processor.
- **No frozen or cut-off machine** under this load. `cluster.rs` freezes machines with little load.

## Tests for the change of day

No test waits for a real midnight. Tests either give the server a clock they move by hand, or start the program with `--now` a fraction of a second before midnight. `bins/exchange/tests/suite/days.rs`:

- People join and trade over several midnights. After each, every person's cash and shares are read from both logs and compared, and nothing is left set aside.
- A pretend disk fails at each write, sync and rename of the change in turn, both while running and at start-up. The next start must give the same people the same balances.
- The real program is started just before midnight, loaded with new people and orders, and killed at a random moment, 20 times over one folder of logs. Everyone whose `Joined` was heard is still there, each opening matches the close before it, and the fingerprint after every message matches a replay.

The same longer-run and seed settings as the crash tests above apply, with `--test suite midnight`. As there, **it is not a power failure.**

## Tests for the bots

The tests that start the real exchange, in `bins/bots/tests/suite/live.rs`, `load.rs` and `bins/marketdata/tests/live_service.rs`, first ask `cargo` to build it, so that they also work when only this package is tested.

Most of what matters is tested without a network. `simulation.rs` connects the bot code to the engine directly, delays replies and orders by random amounts, and fails if the engine ever refuses an order. It found that a cheaper, larger replacement could be refused, which is now a test in `portfolio.rs`.

## Tests for the web service

`bins/web/tests/suite/` runs the service inside the test, with three stand-ins (`real.rs` uses the real exchange): a pretend GitHub, a pretend exchange that speaks the door and the feed and runs the real engine, and a Postgres server of its own.

**Postgres is needed to run the tests.** They look for `initdb` and `pg_ctl` in the usual Homebrew and Linux folders and on the `PATH`. Each test program starts one server in a temporary folder, reached only by a Unix socket, gives every test its own database, and removes the folder when it ends. No server that is already running is touched.

| File | What it checks |
|---|---|
| `login.rs` | The whole login, a wrong, missing or reused state, a refusal, expiry, logout and the limit on people |
| `trading.rs` | Each kind of order, the same click again, cancels, and what pages hear |
| `security.rs` | One person trying every request with another's ids, other origins, and what is stored |
| `keys.rs` | Making, replacing and switching off a key, and a bot using it |
| `away.rs` | The exchange gone, silent, holding an order, losing it, and a new trading day |
| `portfolio.rs` | 10,000 random trades, each portfolio compared with the engine's balances |
| `units.rs` | Prices, the rate limit and the settings file |
| `machines.rs` | Who leads and the last takeover, and who may ask |
| `crash.rs` | The real program, killed at random moments while clicks are sent and sent again |
| `real.rs` | The real exchange in place of the pretend one: a person and their bot trade, keep it past midnight, and every click trades once while the exchange is killed |

`crash.rs` checks that every click was carried out exactly once, and that nothing secret is in the logs. It kills 8 times. For a longer run, and to repeat one with the seed it printed:

```bash
OPENBELL_CRASH_ROUNDS=200 cargo test --release -p openbell-web --test suite killing -- --nocapture
```

Set `OPENBELL_CRASH_SEED` to reuse a seed.

**What they do not show:** that the real GitHub and the real exchange behave as the stand-ins do, or how a real browser treats the cookies.

## The matching engine

The engine is compared with a second one in `crates/engine/tests/suite/reference.rs`. It is written from the design, keeps one plain list of orders and works out what is set aside by adding them up. After every command the two must give the same events, balances and books. The same run also checks that cash and shares add up to the deposits, that every order is accounted for, that a second engine fed the encoded commands has the same fingerprint, and that the stage 1 replay rebuilds the same books from the feed.

Another test counts how often each interesting case happens, and fails if one becomes rare. For a longer run, which takes about a minute:

```bash
PROPTEST_CASES=40000 cargo test --release -p openbell-engine --test suite the_engine_agrees
```

## Coverage

Coverage lists the lines that no test runs. It is measured on every pull request and shown in the summary of the `coverage` job for Rust, and of the `web` workflow for the terminal.

**It does not show that a line is tested.** A line can run in a test that never looks at the result. So we use it to find what we forgot, and no build fails on a percentage. Planting bugs in review shows whether the tests would notice a mistake.

For the terminal, with a page to browse in `web/coverage/index.html`:

```bash
pnpm --dir web coverage
```

For Rust, which needs [cargo-llvm-cov](https://github.com/taiki-e/cargo-llvm-cov) installed:

```bash
cargo llvm-cov --workspace --html
```

The CI job has two extra settings, `%c` in the file name and `runtime-counter-relocation`, which save the counts as the program runs. Without them the market data service looks untested, because its test stops it before it can save them.

The code that connects to a real browser (`main.tsx`, `browserSocket.ts`, `browserFrames.ts` and part of `Charts.tsx`) is not covered. It is checked by opening the terminal.

The crash tests kill the exchange at random moments, which can leave one of its coverage files half written. The report skips such a file with a warning, and fails only if no file can be read.

## Fuzzing

Fuzzing feeds a parser generated input and keeps the inputs that reach new code.

```bash
./scripts/fuzz.sh 60
```

The number is seconds per target, 10 if left out. All targets run at once. It needs one more tool:

```bash
cargo install --locked cargo-fuzz@0.13.2
```

It also needs a nightly compiler, pinned in `fuzz/rust-toolchain.toml`. The rest of the project stays on stable. Install the nightly by hand with the command below. Without `--no-self-update`, a failed update of `rustup` can leave every `cargo` command broken, which happened to us once.

```bash
rustup toolchain install nightly-2026-12-15 --profile minimal --no-self-update
```

| Target | What must hold |
|---|---|
| `parse` | A parsed message matches the bytes it came from, and a published one survives encoding. An error describes what is actually wrong |
| `frames` | `FrameReader` agrees with a simple splitter, however small the pieces it reads |
| `ouch_inbound`, `ouch_outbound` | A decoded message survives encoding, and every field we keep is written where it was read |
| `soup` | `PacketReader` gives the same packets wherever the stream is cut, and agrees with a simple splitter |
| `peer` | A frame between machines that decodes encodes back to the same frame |
| `status` | A status line that is read writes back to the same bytes |

CI runs each target for 30 seconds. A failing input is saved under `fuzz/artifacts/`. Turn it into a regression test before fixing the bug.

**One gap:** `cargo-deny` does not check the dependencies of `fuzz/`. They are used only for testing.

## When a bug is found

1. Write a test that fails because of it.
2. Fix it.
3. Keep the test.
