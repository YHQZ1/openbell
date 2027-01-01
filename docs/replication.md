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

The core takes orders only while few batches are unsaved, so orders that arrive during a save go into the next batch together.

**One disk queue** does ballots, removals, saves, new files and reads of old batches, in the order asked. The core never reads a file: a batch it no longer holds in memory is asked for and arrives later in its inbox. A batch being saved is already in memory, so it is sent while it is saved.

Applying is done in small steps, so that a machine catching up still answers heartbeats.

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

Every machine takes the engine's fingerprint at the same places: after each empty message and after every message whose number is a multiple of a fixed step. The leader sends its latest one, with its clock. A follower with another value at that number stops.
