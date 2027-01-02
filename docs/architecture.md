# Openbell architecture

Draft 1, January 2027. This is an independent project with no connection to Nasdaq and no real money.

## What it is

A working replica of the core of a stock exchange. It takes in orders, matches buyers with sellers, publishes what happened, and keeps running when machines fail.

**The promise:** an acknowledged order is never lost, no trade happens twice, and every replica reaches exactly the same state.

## The one big idea

Every order goes through a **sequencer**, which gives it the next number: 1, 2, 3 and so on. Every other component reads that same numbered stream and nothing else.

If two programs start empty, read the same messages in the same order and contain no randomness, they end up identical. That single fact gives us standby engines, crash recovery, replay, audits and debugging.

```
 bots / traders
      |  OUCH over SoupBinTCP
 order gateways ---- login, limits, format checks
      |
 SEQUENCER (3 replicas, one leader)
      |  one numbered stream, saved to disk on a majority
      +--> matching engine, primary  --+
      +--> matching engine, standby    |  trades and book changes
                                       v
      +--------------------------------+
      +--> market data  --> ITCH over MoldUDP64, feeds A and B
      |                 --> WebSocket --> terminal and control room
      +--> gap recovery --> resends missed messages
      +--> ledger       --> Postgres
      +--> surveillance and history --> ClickHouse
```

## Rules the code must follow

1. **The core is deterministic.** No clock reads, random numbers, network calls or hash-map iteration order inside the engine. Time arrives as part of each message.
2. **Nothing is acknowledged until a majority has it on disk.**
3. **Money and prices are integers.** All arithmetic is checked for overflow.
4. **Resending is always safe.** Each client numbers its orders, and old numbers are ignored.
5. **One owner per fact.** The log is the truth. Everything else can be rebuilt from it.
6. **Slow readers never slow the core.** They fall behind and catch up from the log.

Rules 2 to 5 each prevent a bug found in the first version ([lessons](lessons-from-v1.md)): lost trades, the overflow bypass, double settlement and stale balances.

## Protocols

These are Nasdaq's published formats, read from the specs on nasdaqtrader.com.

| Protocol | Job | Key behaviour |
|---|---|---|
| **OUCH 5.0** | Traders send orders | Each order carries a `UserRefNum` that must keep increasing. Lower numbers are treated as resends and ignored, so clients can safely resend after a disconnect |
| **SoupBinTCP 3.00** | Session under OUCH | The server's messages are counted. After a disconnect, the client asks to continue from its next number. Heartbeats after 1 second of silence |
| **ITCH 5.0** | Public feed of the book | Big-endian binary. Prices have 4 implied decimals, and time is nanoseconds since midnight |
| **MoldUDP64 1.00** | Multicast under ITCH | A 20-byte header holds session, sequence number and count. Receivers spot gaps and request a resend |

We start with a subset of OUCH: enter, replace, cancel, and their responses.

## Main decisions

The longer reasoning for the biggest ones is in [decisions](decisions/README.md).

| Decision | Why | What we give up |
|---|---|---|
| **Rust for the whole backend** | No garbage collector, and one shared protocol library | Slower start than Go |
| **Single-threaded engine per group of symbols** | Deterministic, no locks | One engine cannot use many cores, so we split symbols |
| **Leader election inside the replicated log (Raft)** | One system decides both who leads and what is saved. Chosen over etcd | More to understand in stage 3 |
| **Risk checks inside the engine's stream** | Balances can never go stale | The engine does slightly more work per order |
| **Our own log files, no Kafka or Redis** | The sequenced stream already provides order and replay | We write and test the storage code |
| **Postgres only for accounts and ledger** | Good for queries, too slow for the trading path | Ledger runs slightly behind live trading |
| **No Kubernetes** | It hides the CPU and network control we need | We script deployment ourselves |

We write Raft ourselves, and build the simulator first ([why](stage-3-unkillable.md#the-four-choices)).

## Repository layout

```
crates/
  protocol/    ITCH, OUCH, SoupBinTCP, MoldUDP64
  book/        order book
  engine/      matching and risk
  sequencer/   numbering, log
  raft/        who leads and what is committed
  sim/         deterministic crash simulator
bins/          replay, marketdata, exchange, ledger
web/           terminal and control room
deploy/  docs/
```

In stage 2, `exchange` holds the gateway, sequencer and engine in one program. In stage 3 each of three machines runs that whole program. Stage 4 can split it if the numbers ask for it.

## Stages

| Stage | You can show | Done when |
|---|---|---|
| 1. Replay | A real Nasdaq day playing in a live terminal | The book rebuilds with no errors ([spec](stage-1-replay.md)) |
| 2. Exchange | Bots trading with each other | Replaying the log gives an identical state ([spec](stage-2-exchange.md)) |
| 3. Unkillable | Kill the leader at full load | Thousands of simulated crashes, no lost or repeated trade ([design](stage-3-unkillable.md)) |
| 4. Fast and big | Published latency numbers | Anyone can rerun the benchmark on Linux ([design](stage-4-fast-and-big.md)) |
| 5. Full venue | Auctions, surveillance, ledger, control room | The ledger balances after every chaos run |

## Limits and open points

- **Market data terms.** Nasdaq's sample files are publicly downloadable, but I found no licence for them. We use them locally, never commit them, and don't host a public replay until that is settled. The public demo uses data from our own exchange.
- **Development is on a Mac.** Correctness work is fine there. Figures from it say little about a Linux server, and no server will be rented, so [stage 4](stage-4-fast-and-big.md#6-linux) says what its figures are worth.
- **Multicast** is not supported by default on most cloud networks, so [stage 4 leaves it out](stage-4-fast-and-big.md#the-choices).
