# Three machines as one exchange

How `bins/exchange` runs as three copies. Why there are three is in the [stage 3 design](stage-3-unkillable.md), the rules that decide who leads are in [the Raft page](raft.md), and the files are in [the log format](log-format.md).

## Threads and queues

One rule shapes this: **the thread that holds the Raft rules never waits for a disk or a socket.** If it did, one slow disk or one frozen machine would stop the heartbeats and start an election.

| Thread | Holds | Waits for |
|---|---|---|
| **core** | `Raft`, the engine, the client streams, recent batches in memory | Its inbox only |
| **disk** | Every log file and the ballot | The disk |
| **send**, one for each other machine | One connection to it | The socket |
| **receive**, one for each connection from another machine | That connection | The socket |
| client threads | One client each, as on one machine | The socket |

| Queue | From, to | When full |
|---|---|---|
| inbox | receive and disk threads to core | The sender waits. Only its own connection slows |
| orders | client threads to core | The client waits, as on one machine |
| disk jobs | core to disk | Never fills: the core limits what is unsaved |
| to another machine | core to send | The message is dropped. Raft sends again |

The core takes orders only while fewer than 2 batches are unsaved and fewer than 10,000 messages are unapplied, so orders that arrive during a save go into the next batch together, up to 4,000 of them. [Raising the first two limits did not help](benchmarks.md#bigger-batches).

**One disk queue** does ballots, removals, saves, new files and reads of old batches, in the order asked. The core never reads a file: a batch it no longer holds in memory is asked for and arrives later in its inbox. A batch being saved is already in memory, so it is sent while it is saved.

Applying is done in small steps, so that a machine catching up still answers heartbeats.

### Letting a follower catch up

A follower saves one batch with one sync, and the leader makes at most one batch per sync of its own. A follower that has fallen behind therefore never gains on a busy leader: in the [kill test](testing.md#killing-leaders-under-load), a machine started again at 2,000 orders a second was still behind after 30 seconds.

So a leader rests for a follower that is **more than 16 batches behind**: after each of its own saves it proposes nothing for as long as that save took. It then makes about half as many batches, each holding more orders, and the follower gains. It stops resting when the follower is **within 3 batches**.

| Choice | Why |
|---|---|
| Start at 16 | A follower may have 8 batches on their way to it, so a healthy one stays below 16. Starting at 3 could not be told apart from 16 in three passes at 100,000 and 125,000 orders a second, so the margin is caution, not a measured gain |
| Stop at 3, not at 16 | Once the rest stops the two save at the same rate, so the gap stays as it is. With one level, the returned machine stayed about 16 batches behind for good |
| Only a follower heard from within 600 ms | A dead machine must not slow the exchange |
| The time of one save, not of the busy stretch | A disk under load is never idle for long. Timing the whole busy stretch made clients wait about half a second whenever a follower was killed |

Both levels count batches, because each batch costs the follower one sync whatever its size. 16 batches of 4,000 orders are about 4 MB, inside the 32 MiB of recent batches a leader keeps in memory.

The cost is throughput while a machine catches up, for about as long as it takes. A machine that was away for long holds the exchange at the slower pace for longer.

Writing several batches with one sync would have let the follower catch up without slowing the leader. It was not done, because [recovery](log-format.md#recovery) relies on a batch being written only after the one before it is on disk.

## Starting

1. Read the ballot. Missing or damaged means **unsure**.
2. Open the newest day file. If its end must be cut, save "unsure" first. If there is no file at all and there is a ballot, save "unsure" before making one.
3. Open older day files, newest first, for as long as each one leads up to the next. Their batches are what a machine that is behind can be sent.
4. Apply the opening of the newest file and nothing else. The rest waits until a leader says it is committed.

A machine with an empty folder makes a file named `19700101.log`. It holds message 1 until the first real day starts.

## Midnight

Only the leader looks at the clock. When a new day is due it stops taking orders and proposes, in one batch, the closing of the market and a message that names the new day. That message is an entry the engine cannot read: a marker byte, then the day.

When a machine applies it, it works out the opening from its own setup and everyone's cash and shares, and asks the disk thread for a new file. Messages that were already saved after the marker are written into the new file before it takes the old one's place, so a file always begins right after its marker, on every machine.

A new leader takes no orders until its own empty message is committed and applied, so it has applied the marker if there was one. It cannot propose a second one by mistake.

## Time

In a log shared by three machines the time of a message is nanoseconds since 1970. It never goes back, across leaders or days. The engine is given the time of day, worked out from the day the machine is on. A time below one day in nanoseconds is one written by a single machine and is already a time of day.

## Clients

Only a leader that has applied its own empty message, and has no new day due, lets clients in. Any other machine closes a new connection at once. Losing the lead closes every client connection. Every machine keeps the same client streams, so a client that moves to the new leader asks for the message after its last one.

## Comparing copies

Every machine takes the engine's fingerprint at the same places: after each empty message and after every message whose number is a multiple of a fixed step. The leader sends its latest one, with its clock. A follower with another value at that number stops. The step is 10,000 messages, because a fingerprint reads every resting order: 95 µs with 1,000 of them, 1.3 ms with 10,000, 15 ms with 100,000 and 140 ms with a million (release build, Apple M-series).

## Running it

```bash
cargo run --release -p openbell-exchange -- --config bins/exchange/example.json --logs target/a \
  --machine A --machines 127.0.0.1:7950,127.0.0.1:7951,127.0.0.1:7952
```

`--machine` says which one this is. `--machines` gives the address each of A, B and C listens on for the other two, in that order. Both or neither. The three need the same list, a config with the same stocks, accounts and deposits and the same rules, and each needs its own folder. On one computer they also need their own `--port`, `--feed-port` and `--door-port`.

A machine prints `leading, term N` or `not leading, term N` when that changes, and says why it refused another. **The connections between machines are not encrypted or authenticated.** Put them only on a network you trust.

A brand-new set needs all three running to elect its first leader, because none of them can yet be sure of what it has seen. After that two are enough.

### Starting from a folder that one machine wrote

Stop the exchange, copy its whole log folder to all three machines, and start them. Each starts as unsure, because there is no ballot, and they agree among themselves.

That first file's opening holds the accounts and deposits, and openings are never sent. So if one of the three later loses its whole folder, it stops and asks for a healthy machine's folder to be copied to it. A set that began as three has no such opening and fills an empty folder by itself.

Files from before log version 2 number their messages from 1 in every file, so they cannot be chained to the ones after them. A machine that needs messages from such a day cannot be sent them, and the leader says so: copy a healthy machine's folder to it.

Running a shared folder on one machine again is refused, because it would add messages the other two never saw. Deleting the `ballot` file allows it, at the price of leaving the other two behind for good.

## How a client finds the leader

The bots, web service and market data service each take one address or several with commas between, in machine order A, B, C. A machine that is not leading closes a connection before it answers the login, so a client takes that as "not here" and tries the next address. A refused login is an answer, and stays an error.

A client starts with the machine that last let it in. After a full round with no leader it waits 50 ms and goes round again. Having moved, it asks for the message after its last one in the same session, by asking for the last one again and checking that the same bytes come back. A later session is a new trading day.

| | One address | Several |
|---|---|---|
| Wait for a login answer | 10 s, web 5 s | 1 s |
| Silence before giving a connection up | 10 s, web 5 s | 3 s |
| After a silent connection | Try it again | Try the next first |

The shorter limits are for a **frozen** leader, which accepts connections and says nothing. The others elect a new leader in under a second, but a client only learns of it after 3 seconds of silence. In the test that freezes the leader, the next click is answered about 3 seconds later. A killed leader closes its connections, and the next click is answered in under a second.

A leader that wakes up may not yet know it has been replaced, and be behind what the client has read. With several addresses, a machine that is on an earlier day or shorter than what was received is passed over for up to 5 seconds before it counts as lost messages.

### Three on one computer

```bash
./scripts/market.sh --machines
```

It keeps its files in `target/market-three`, with a folder each for `a`, `b` and `c`, and refuses a folder that holds one machine's log. The client ports are 7900 to 7902 for A, 7920 to 7922 for B and 7940 to 7942 for C, their [status ports](#asking-a-machine-how-it-is) are 7903, 7923 and 7943, and they reach each other on 7950, 7970 and 7990. It prints each machine's process id, so that the leader can be killed. `OPENBELL_PORT_OFFSET` adds a number to every port.

## Asking a machine how it is

With `--status-port N` a machine also listens there, on this computer only. Whoever connects gets one line and is then closed. Nothing is read from them and no login is asked. It works on a follower, which closes every client, and the option is only for one of three machines.

```
openbell 1 B trading 5 1234 1230
```

| Part | Meaning |
|---|---|
| `openbell 1` | What this is, and the version of the line |
| `B` | Which machine: `A`, `B` or `C` |
| `trading` | `following`; `leading`, elected but not taking orders yet; or `trading`, the leader that takes orders |
| `5` | Its term |
| `1234` | The last message it has saved to its own disk |
| `1230` | The last message it knows two machines have saved |

The line holds no account, order or password. The parser in `crates/protocol/src/status.rs` accepts a line only if writing it again gives the same bytes.

**It cannot slow the exchange.** After each turn the core thread puts these numbers where another thread can read them, and if that thread is reading at that moment, the core skips the copy rather than wait. The other thread writes without blocking, so someone who connects and reads nothing costs nothing. Answering one question took about 7 µs of processor time, measured on one laptop on 2 January 2027.

Because a separate thread answers, a machine whose core had stopped working would still answer, with numbers that no longer move.

## Between machines

Each machine opens one connection to each other machine and only sends on it. The first frame each way is a hello. A frame is a 4-byte length, then a kind byte and its fields. Numbers are big-endian, a flag is a byte 0 or 1, a machine is a byte 0, 1 or 2, and a mark is a term and a number, 8 bytes each. A length over 4 MiB and 1 KiB, unknown kind, wrong flag, short frame or leftover byte closes the connection.

| Kind | Frame | Fields, in order (u64 unless said) |
|---|---|---|
| 1 | Hello | `OBELPEER` (8 bytes), version (u16, 1), machine, rules version (u32), setup fingerprint (32 bytes) |
| 2 | AskVote | term, trial flag, last mark, candidacy |
| 3 | Vote | term, trial flag, granted flag, sure flag, candidacy |
| 4 | Append | term, round, previous mark, committed; proof flag, then nonce, end, third-is-sure flag; batch flag, then batch term, first number, count (u32), day (u32), and for each entry its time, length (u32) and bytes |
| 5 | Appended | term, round, accepted flag, through, sure flag, nonce |
| 6 | Check | term, clock; state flag, then message number and fingerprint |

A hello is refused, with the reason printed, if the version, rules or setup differ, or the machine is not the one expected at that address.

An entry's bytes are empty (a new leader's first message), `1` and a day as u32 (a new day), or an engine command.

## What it does not do

- Catching up is one batch per disk sync on the follower. A machine days behind takes as long as the days had batches, and the leader [rests for it](#letting-a-follower-catch-up) all that time.
- The client streams and every recent batch not yet applied or sent are in memory.
