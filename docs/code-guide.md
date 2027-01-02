# Code guide

The code has no comments, so this guide explains how to read it. Start with `frame.rs`, then `itch.rs`, then the order book in `crates/book`, then the replay tool: `lib.rs` and `main.rs`. The [matching engine](#the-matching-engine) builds on the order book and can be read next. [The exchange](#the-exchange) joins the engine to the log and the network, and [the bots](#the-bots) trade on it. The [web service](#the-web-service) trades for people. The [market data service](#the-market-data-service) and the terminal come last.

## How the pieces connect

A **crate** is one unit of Rust code. A library crate has `lib.rs` and is used by other code. A binary crate has `main.rs` and can be run. The root `Cargo.toml` joins them into one **workspace**.

```
bins/bots/src/                trading bots and the load test
        | OUCH orders in, ITCH feed out
bins/exchange/src/            the running exchange
        | uses
crates/engine, crates/sequencer, crates/protocol

bins/web/src/                 logs people in and trades for them
        | OUCH through the exchange's private door, ITCH feed out

web/                          the pages and the terminal, in a browser
        | WebSocket
bins/marketdata/src/          plays a file, or follows the running exchange
        | uses                (live mode, and the bots, reach the exchange through crates/client)
bins/replay/src/main.rs       opens the file, loops, prints the report
        | uses
bins/replay/src/lib.rs        one book per stock, the checks and the state hash
        | uses
crates/book/src/lib.rs        the order book for one stock
        | uses
crates/protocol/src/
        frame.rs              cuts the file into messages
        itch.rs               turns each message into a Rust type, and back
        ouch.rs               orders going in and replies coming out
        soup.rs               login, heartbeats and packet boundaries
        status.rs             the line a machine answers about itself
```

## frame.rs: cutting the file into messages

Each message in the file is a 2-byte length followed by that many bytes. `FrameReader` hands them out one at a time.

**`FrameReader<R>` is generic.** `R` is anything that implements `Read`, so the same code reads a compressed file in the tool and a plain byte array in the tests.

**The signature to understand:**

```rust
pub fn next_frame(&mut self) -> io::Result<Option<&[u8]>>
```

| Part | Meaning |
|---|---|
| `io::Result` | Reading may fail |
| `Option` | There may be no more messages |
| `&[u8]` | You borrow the message and do not own it |

The reader has one buffer and reuses it for every message. A returned message points into that buffer, so the compiler makes you finish with it before you ask for the next one. That means no new memory per message, and no risk of reading overwritten data.

**Why the first byte is read alone.** If the file ends before a message starts, the day is complete. If it ends in the middle of one, the file is cut off. Reading both length bytes together would hide the difference.

## itch.rs: turning bytes into types

**`Price` and `Symbol` are newtypes.** Each wraps a plain value in its own type, so a price cannot be passed where a share count is expected. It costs nothing at run time. `Price(2_000_200)` means $200.02, because prices are whole numbers of ten-thousandths of a dollar.

**`Body` is an enum with data.** A message is exactly one of its variants, and `match` makes you deal with each.

**`parse` works in three steps:**

1. Look up the type in the first byte, and the length the spec gives for it.
2. Reject the message if its length is different.
3. Read each field from its fixed position.

Step 2 is why step 3 is safe: once the length is right, every position is in range.

**`bytes::<N>` uses a const generic.** `N` is a number known at compile time. The compiler works it out from the type that is needed, so one helper serves 2, 4 and 8-byte fields.

**Big-endian** means the most significant byte comes first. `from_be_bytes` converts it to the order your machine uses.

**The timestamp is 6 bytes**, and Rust has no 6-byte integer. We read 2 bytes and 4 bytes, shift the first part left by 32 bits and join them.

**Fields that are easy to misread:**

| Field | Meaning |
|---|---|
| `locate` | A short number for the stock, valid for one day. Zero means the message is not about one stock |
| `OrderExecuted.shares` | Shares traded now, not in total |
| `OrderExecuted.price` | Filled only if it differs from the order's own price |
| `OrderExecuted.printable` | If false, leave it out of volume, because it is reported again later |
| `OrderCancelled.shares` | Shares removed, not shares left |
| `HiddenTrade` | Does not change the visible book |
| `Other` | A valid type that we count but do not decode yet |

**`Message::encode` is `parse` backwards**, for the messages our exchange publishes. `Body` does not keep every field the spec has, so encoding fills the rest with fixed values, named at the bottom of the file. A stock is announced as an ordinary common stock that takes orders of any size. It refuses `HiddenTrade` and `Other`, which we only read.

`bytes.rs` holds the helpers that read a number at a fixed position. `itch.rs` and `ouch.rs` share them.

## ouch.rs: orders in, replies out

`Inbound` is what a program sends: enter, replace or cancel. `Outbound` is what it hears back. Both are read and written, because our bots are clients too. As in `parse`, the type and length are checked first, so every fixed position is in range.

**Reading an order has three outcomes,** and the difference matters:

| Result | Meaning | What the gateway can do |
|---|---|---|
| `Ok(Decoded::Supported)` | A request we can carry out | Pass it on |
| `Ok(Decoded::Unsupported)` | A real order asking for something we do not do | Send the engine a refusal with the same request number and client order id |
| `Err` | Not an OUCH message | Nothing can be answered |

Unsupported means: hidden or attributable display, sell short, a cross, an intermarket sweep, a time in force other than day or immediate-or-cancel, and any option. Every field is checked before this is decided, so a message that is both unsupported and broken is an `Err`.

**The appendage** is the optional tail of a message: a total length, then options, each with its own length, a tag and a value. We check that the lengths add up and then **refuse every option**, including ones that would change nothing. Ignoring one such as a minimum quantity would trade differently from what was asked, and one rule is easier to check than a list of exceptions. A cancel has no rejection message, so a cancel with an option is reported as `UnsupportedCancel`, and the gateway decides what to do with it.

**Rules about size, price and stock are not checked here.** A size of zero decodes, and the engine rejects it, so that the refusal is numbered and saved.

**Fields we do not keep** are written as: capacity `O` (other), display `Y`, no sweep, no cross. In a self-match cancel, the liquidity flag is `A` and the strategy `O` (cancel the oldest).

## soup.rs: packets on a connection

A TCP connection is a stream of bytes with no boundaries. SoupBinTCP puts a length in front of each packet.

**`PacketReader` does no reading of its own.** The caller hands it whatever bytes have arrived, and calls `read` until it returns `None`:

```rust
while let Some(packet) = reader.read(&mut input)? { ... }
```

`input` is a `&mut &[u8]`: the reader moves the caller's slice forward past what it has taken. It takes no more than one packet needs, so its buffer is allocated once, at the limit given to `new`. A longer length, or zero, is an error as soon as those two bytes arrive, and the reader stays failed. The connection should then be closed.

**A packet is then decoded** as a `ClientPacket` or a `ServerPacket`, depending on which side you are. Both borrow from the packet, so nothing is copied.

**Padding.** Username and password are padded on the right, and the session name and sequence number on the left. The spec does not say which side the client's requested session and number use, so we write them on the left, as the server does, and accept either. The spec makes username and password case-insensitive, and comparing them that way is left to the gateway.

## The order book

`crates/book/src/lib.rs` holds the waiting orders of one stock. It records what the feed says and does not match orders itself. The reasons for its shape are in the [design](stage-1-replay.md#order-book-design-first-version).

**Three structures work together:**

```
bids / asks     price  -> Queue { first, last, shares }
slots           position -> Slot { order, prev, next }
positions       order number -> position
```

Say three orders wait at $200.00, in positions 0, 4 and 2:

```
Queue   first = 0, last = 2
slots   0: next 4     4: prev 0, next 2     2: prev 4
```

To delete the middle one, look up its position, then point 0 and 2 at each other. Nothing is searched or moved, however long the line is.

**Why positions instead of references.** In a linked list, each order is pointed to from both sides. Rust allows only one owner, so a list of references fights the compiler. Here the `Vec` owns every order and a link is just a `usize`. The price is that the compiler cannot spot a wrong link, which is why the random test matters. A wrong link can also form a loop, so that test stops reading after one more order than can exist, and fails instead of running forever.

**What each action does:**

| Action | Feed messages | Effect |
|---|---|---|
| `add` | `A`, `F` | Joins the queue at its price, behind every lower order number |
| `reduce` | `E`, `C`, `X` | Takes shares away and keeps the place in line. At zero, it deletes the order |
| `delete` | `D` | Unlinks the order. If it was the last one at its price, the price goes too |
| `replace` | `U` | Deletes the old order and adds the new one, which normally puts it at the back |

**Finding the place in line.** `add` starts at the back and steps forward past any order with a higher number. Numbers almost always rise, so it normally stops at once. Around the opening, real Nasdaq data announces [older orders late](stage-1-replay.md#what-it-taught-us), and then it walks. The walk is as long as the number of newer orders at that price.

**Every check comes before the first change.** That is how a refused action leaves the book untouched.

**`slots` and `free`.** A deleted order's position goes on the `free` list, and the next `add` takes it. The `Vec` grows only to the largest number of orders waiting at once. An old order stays in its freed slot until it is overwritten, but nothing points to it.

**Reading the book.** `best_bid`, `best_ask` and `first` look straight at one end of a `BTreeMap`. `first` is the order next in line at the best price. `depth` gives one line per price and `orders` gives every order, both best first. They return iterators, so nothing is copied until you ask for it. Bids run from the highest price down and asks from the lowest up. Those are two different iterator types, and `Box<dyn Iterator>` lets one function return either. It costs one small allocation per call.

**The two `expect` calls that guard totals, and the one in `queue_mut`,** can fail only if the book itself has a bug. Stopping is better than carrying on with a wrong book.

## The matching engine

`crates/engine` is our own exchange: accounts, orders, trades and money. The rules it follows are in the [stage 2 design](stage-2-exchange.md#how-the-parts-fit). No program uses it yet.

There is one way in:

```rust
pub fn apply(&mut self, time: u64, command: &Command, events: &mut Vec<Event>)
```

It returns nothing. A refusal is an event like any other, and the events are added to the end of the list the caller passes in.

| File | What it holds |
|---|---|
| `command.rs` | Everything that can be asked, and its bytes in the log |
| `event.rs` | Replies to one account, public feed messages, refused setup commands, and how each is hashed |
| `account.rs` | `Holding`: a total and the part set aside |
| `engine.rs` | The state, the setup commands, the market opening and closing, and the fingerprint |
| `trading.rs` | Enter, replace, cancel and matching |

**Read `enter` first.** It uses up the request number, checks the order, sets money or shares aside, says "accepted" and calls `execute`. `execute` takes the first order in line on the other side while the price is acceptable, then either leaves the rest in the book or cancels it.

**Each fact is kept once.** A waiting order's side, price and open shares live in the book. `orders` adds what the book does not know: whose it is, its request number and what has filled. Each account's `live` map finds the order number from a request number.

**Money.** A buy sets aside `shares * limit price`, and a sell sets aside the shares. Every way of leaving the book goes through `remove`, which releases exactly that. A fill releases at the order's own limit and pays the trade price, so a better price needs no separate refund.

**Why no balance can overflow.** A trade only moves money from one account to another. So the engine counts everything ever deposited, and refuses a deposit that would take that count past 64 bits. No account can then hold more than fits. Shares work the same way, counted for each stock. The dearest order, 999,999 shares at $199,999.99, costs about 2 × 10^15 ten-thousandths of a dollar, far below the limit of about 1.8 × 10^19.

**Determinism.** Every map is a `BTreeMap`, which is read in key order. `clippy.toml` in the crate forbids hash maps, clocks and threads, and `lib.rs` also forbids floating point and unchecked arithmetic.

**The fingerprint.** Each event is hashed as it happens into a running hash. `fingerprint` takes a copy and adds the books, accounts and counters. The bytes are written out by hand, because Rust's built-in hashing may change between compiler versions. The hash itself is `Fnv1a` in `crates/book`, shared with the replay tool.

**Where the design says nothing,** the engine does this:

| Case | What happens |
|---|---|
| A new order or refusal for an account that was never opened | Rejected as an unknown account, and no number is recorded |
| A replace or cancel for such an account | Ignored |
| An order wrong in several ways | The first of: unknown stock, market not open, size, price, money |
| A replace with a used number and invalid details | Ignored, so a resend can never cancel anything |
| Closing a market that is not open | Refused |
| A deposit or stock that cannot be taken | Refused. Stocks run out after 65,535 |
| Cancel's "intended size" | The order's total size, counting what has filled, as in OUCH |
| A day replacement that meets an order on the other side | The old order leaves the feed, the fills follow, and any rest is added again |
| A day replacement that meets nothing | One `OrderReplaced` message |
| One trade | A reply to the new order, then to the waiting one, then the feed |

## The replay library

`bins/replay/src/lib.rs` is a library so that tests can feed it messages without a file. `Market` owns one book per stock and `apply` takes one parsed message. What each check means is in the [design](stage-1-replay.md#replay-checks-first-version).

**Stocks are in a `Vec`, and `locate` is the position.** Finding a stock is then one step, and walking the list visits stocks in `locate` order, so the state hash does not depend on how a `HashMap` happens to be arranged. The list grows to the highest `locate` seen, and a number never used holds an empty book, which adds nothing to the hash.

**Every book change goes through `change`.** It takes the action as a closure, a small function passed as a value. One place then counts refusals and compares the best prices.

**`execute` looks before it changes.** An execution can fill an order and remove it, so whether it was first in line has to be asked first.

**`wrapping_mul` in `fingerprint`** is deliberate. FNV is defined to throw away the bits above 64, unlike money arithmetic, which is checked.

## main.rs: the replay tool

The input passes through layers, each wrapping the one before: file, buffer, decompressor, buffer, `FrameReader`.

It counts messages that fail to parse or do not fit a book and carries on, then exits with an error at the end. One bad message should not hide the rest of the report.

## The market data service

`bins/marketdata` plays a file to a browser, or shows our own exchange [live](#live-mode). The [design](stage-1-replay.md#live-view-first-version) says what replay does, and [marketdata.md](marketdata.md) lists the messages.

| File | What it holds | Touches sockets or clocks |
|---|---|---|
| `viewer.rs` | One viewer's replay: pacing, sampling, grouping, commands | No |
| `replay.rs` | Reading messages one ahead, and applying them to a `Market` | No |
| `wire.rs` | The messages, and turning them to and from JSON | No |
| `live/board.rs` | Live mode: the books, trades and samples of the running exchange | No |
| `live/watcher.rs` | Live mode: what one viewer has been sent | No |
| `live/feed.rs` | Live mode: the one connection to the exchange | Yes |
| `config.rs` | The feed login, from the exchange's config file | Files |
| `options.rs` | Command line words and the date in a file name | No |
| `server.rs` | The WebSocket, the limits, and one thread for each viewer | Yes |
| `main.rs` | Starts the server | Yes |

**Time is an argument.** `Viewer::tick` is told how much real time passed. It never reads a clock, so a test can say "100 ms passed" and check exactly what happened, without sleeping. `Board` is told the time in the same way. Only `server.rs` and `live/feed.rs` look at the real clock.

**Looking one message ahead.** The replay must stop before a message that is later than the current market time, so `Replay::peek` reads it and keeps it until `apply` takes it.

**Messages are pulled, not pushed.** `next_message` is called only when there is room to send. Until then, changes pile up in places with a fixed size, and the newest book is read at the moment of sending. That is the whole answer to slow browsers.

**Threads and async.** `async` lets one thread look after many sockets, by switching tasks whenever one has to wait. A task that calculates for a long time never waits, so it would stall the others. Each replay therefore runs on its own ordinary thread, and the two sides talk through **channels**, which are queues between threads. Both have a fixed size.

**`select!`** waits for whichever happens first: a message from the replay thread to send, or one from the browser. When either side closes its end of a channel, the other notices and stops, so nothing needs to be told to shut down.

**A `Semaphore`** counts the free places. A viewer takes a permit and gives it back by dropping it, which Rust does on its own when the permit goes out of scope, even if the thread panics.

**Serde derive.** `#[derive(Serialize)]` writes the code that turns a type into JSON. `tag = "type"` puts the variant name in a `type` field, and `flatten` lifts the fields of the inner value up beside `v`.

**`use<>`** in `impl Read + use<>` says that the returned reader borrows nothing from the arguments, so it can outlive them.

### Live mode

```
exchange --(one feed connection)--> Board <--read by-- one Watcher per viewer --> browser
```

**One `Board`, many viewers.** The service logs in to the feed once. Every message changes the books in one `Board`, behind a lock. A viewer has no books and no queue of messages: its `Watcher` holds a few numbers saying what it has been sent, such as the id of the newest trade. About 60 times a second it takes the lock, compares those numbers with the board, and builds the messages.

**So memory is bounded, and nobody waits for anybody.** A viewer costs one small struct and its socket. A slow one is not sent anything until its socket has room, and then gets the book as it is now: it skips the versions in between. The feed reader only ever waits for the lock, which is held while messages are built and never while they are written.

**What the board keeps for each stock:** the newest 50 trades, for a viewer who joins late, and the newest 256 samples (128 seconds), for a viewer who falls behind. A late joiner starts with the book and the trades, not with old samples.

**The five states**, sent to the terminal as a [`feed` message](marketdata.md#live-mode):

| State | Meaning |
|---|---|
| `connecting` | Not yet logged in |
| `catching-up` | Reading what was published before now. `behind` counts the messages left |
| `live` | Up to date |
| `lost` | The connection is gone. The last books stay, and market time stops |
| `broken` | The exchange cannot be followed any more. The books are thrown away |

**Only a live board takes samples,** so reading an hour of old messages does not invent an hour of chart. **Market time** is the newest timestamp on the feed plus the real time since it arrived, so the clock moves in a quiet market.

**After a restart of the exchange** the [client](#the-client-library) asks for the next message it needs, so the books carry on where they were. On a new trading day the books and trades are cleared and filled again from the new stream, and the chosen stock stays chosen. A lost log or an earlier day ends in `broken`, and the service has to be restarted: a book built from two different histories would look right and be wrong.

## The terminal's three sources

The terminal is the market page of [the pages](pages.md), which also explains the buying, selling and portfolio code.

The screen only knows the `MarketSource` interface in [types.ts](../web/src/market/types.ts). `simulatedSource.ts` invents a market and `serviceSource.ts` reads the service, replaying or live. `VITE_MARKET_SOURCE` picks `replay` or `live`, and `VITE_MARKET_URL` changes the service's address.

| File | What it does |
|---|---|
| `wire.ts` | Checks every incoming message field by field. One that does not fit drops the connection |
| `serviceSource.ts` | Keeps the screen's state, reconnects with a delay that doubles up to 10 s, and asks again for the same stock, speed and pause. A live source asks only for the stock |
| `browserSocket.ts` | The only file that touches `WebSocket` and `setTimeout`, so tests use fakes |

**A live market has no pause or speed,** so the controls are replaced by a sentence and Space does nothing. While the exchange or the service is gone, the book is dimmed (`isStale` in [status.ts](../web/src/view/status.ts)), so that old prices do not look current. "The exchange is back" shows for 5 seconds after it returns.

## The log

`crates/sequencer` numbers messages, saves them and gives them back. It treats a message as plain bytes and depends on no other Openbell crate. The [file format](log-format.md) says what is on disk and how a crash is recovered from.

| File | What it holds |
|---|---|
| `format.rs` | The headers as bytes, both versions, and the limits |
| `disk.rs` | Every call that touches the disk, behind two traits |
| `read.rs` | Checking one batch, and the readers |
| `log.rs` | Creating, opening, writing and removing |
| `upgrade.rs` | Turning a version 1 file into version 2 |
| `ballot.rs` | A machine's term, vote and whether it is unsure |
| `error.rs` | What can go wrong |

**The API:**

| Call | What it does |
|---|---|
| `Log::create(path, header)` | Starts a new log. `Header` is the trading day and rules version |
| `create_with_on(disk, path, header, previous, opening)` | Starts a file that carries on from the `Mark` `previous`, with the day's opening in it |
| `Log::open(path, header)` | Checks the header and every batch, cuts an unfinished last one, and upgrades version 1 |
| `open_on(disk, path, header, before_cut)` | The same, and calls `before_cut` with the number of bytes before cutting any |
| `append(term, &[Entry])` | A leader's batch. Returns the number and time given to each entry |
| `save(number, term, &[Entry])` | A follower's batch, kept exactly as it was made |
| `remove_from(number)` | Takes away everything from the batch that starts with that message |
| `opening()`, `entries()` | Read the opening, or the numbered messages. `next_entry` works like `next_frame`: the bytes are borrowed until the next call |
| `batches_from(number)` | Whole batches from the one holding that message. `None` if it is in an earlier file |
| `previous()`, `end()`, `term_at(number)` | The mark before the file, the last mark, and the term of a message. No disk reads |
| `discarded_bytes()` | How much opening cut off |
| `Ballot::load_on`, `ballot.save_on` | Read or replace the ballot |

On one machine the exchange uses one term, `append` and the readers. [Three machines](replication.md) also use `save`, `remove_from`, `batches_from`, `term_at` and the ballot.

The caller gives each entry a time, and `append` raises it if it is earlier than the one before. The returned `Stamp` holds the time that was saved, which is the one to give the engine, so that a replay sees the same.

**`read_batch` is the one place that decides what is a batch.** Opening uses it on the whole file, the readers use it again, and the upgrade uses it on version 1. The readers hold one batch at a time.

**`batches` in `Log` is the index:** where each batch starts and what came before it. Removing is then a truncate and a shorter index.

**`Disk` and `DiskFile` are traits so that tests can replace the disk.** `Log<F = File>` is generic over the file, with the real one as the default. The calls ending in `_on` take the disk to use.

**`unusable`** is set by a failed write, sync or removal. After that, nothing touches the disk again.

## The exchange

`bins/exchange` is the program that joins the three crates. The [design](stage-2-exchange.md#how-the-parts-fit) says what it must do.

### Running it

Start it with the example accounts, which have made-up passwords:

```bash
cargo run --release -p openbell-exchange -- --config bins/exchange/example.json --logs target/exchange
```

Make the folder first, with `mkdir -p target/exchange`. It prints how many messages it replayed, the state fingerprint, and where it listens: orders on port 7900 and the public feed on 7901, on this machine only. Stop it with Ctrl-C, or kill it any way you like. Start it again with the same command and everything is back.

| Option | Meaning |
|---|---|
| `--config FILE` | Stocks, accounts, play money and passwords |
| `--logs DIR` | The folder of logs, one file for each trading day, such as `20270104.log`. It must exist |
| `--now YYYYMMDDTHHMMSS[.sss]` | Start the clock at this UTC time instead of the computer's, and let it run. For tests |
| `--port N`, `--feed-port N`, `--door-port N` | Other ports. 0 picks a free one. The door is opened only if the config has `door` |
| `--status-port N` | With `--machines`: [answer how this machine is](replication.md#asking-a-machine-how-it-is) there |
| `--fingerprints` | Print the state's fingerprint after every message, for the tests |

[The bots](#the-bots) send it orders. To start over, delete the folder of logs.

### The config file

[`example.json`](../bins/exchange/example.json) shows every field but three: `door`, the [web service's login](stage-2-people.md#how-the-two-programs-talk), `login_timeout_ms` (10,000 if left out) and `idle_timeout_ms` (15,000). Account numbers are 1 to 999, and no username may be a number from 1,000 to 999,999, because those are the door's accounts. Money is in whole dollars. A username has at most 6 characters and a password at most 10, because SoupBinTCP leaves no more room.

**The config starts every trading day.** A new log begins with an [opening](log-format.md#the-opening): the stocks, accounts, deposits and market open, saved as commands. A restart on the same day checks that the config still describes the same setup, and refuses to start if it does not. Passwords are not part of it and can be changed at any time. The config is tried on a spare engine first, so a mistake in it never reaches a log. A change to stocks or money takes effect on the next day.

### A new trading day

The day is the date in UTC. The engine thread looks at the clock before each batch, and every 100 ms when nothing arrives. When the date has changed:

1. It closes the market, saved in the old log like any command. Waiting orders are cancelled, and the old streams carry the cancellations.
2. It works out the opening of the new day: the config's setup, then `Join` and `DepositShares` for everyone who joined, with what they closed with. `Engine::carry_over` lists these.
3. It tries that opening on a spare engine. If anything would be refused, for example because the config dropped a stock that someone holds, the program stops and nothing is lost. Put the stock back and start again.
4. It creates the new log with the whole opening already in it ([as one step](log-format.md#creating-a-file)). Message numbers carry on from the old log.
5. It builds new streams, makes them current and ends the old ones. A client gets the rest of its stream, then SoupBinTCP's end of session.

Orders still waiting in the queue from the old day are dropped, unconfirmed. Their request numbers must not count against the new day.

The same code runs at start-up when the newest log is older than today, so being switched off over midnight, or for a week, is handled the same way. No log is made for the days in between. A log older than the newest one is never opened again.

| A crash or disk failure | What the next start finds and does |
|---|---|
| Before the close is saved | An old log with the market open. Closes it, then makes the new day |
| After the close, before the new log | A closed old log. Makes the new day |
| While writing the new log | A `.new` file, which is ignored and overwritten |
| After the rename | A complete new log. Opens it |

The exchange refuses to start if the newest log is later than its clock, and never goes back a day.

### The files

| File | What it holds |
|---|---|
| `config.rs` | The config file, and the setup commands it means |
| `clock.rs` | The trading day, times of day, and the clock |
| `logs.rs` | The names in the folder of logs |
| `today.rs` | The day being traded and its streams |
| `keys.rs` | The bot keys the web service gave, and the bots logged in with them |
| `translate.rs` | OUCH bytes to engine commands, and replies back to OUCH |
| `stream.rs` | Every message sent so far on one session, numbered |
| `book.rs` | The engine and client streams: applying one command and sending its replies, on one machine or three |
| `market.rs` | The engine thread on one machine: save, apply, publish. Also the replay at start, and the new day |
| `entry.rs` | What a logged message is: a command, a new day, or nothing |
| `peer.rs` | The frames between [three machines](replication.md#between-machines) |
| `cluster/mod.rs` | The core thread of three machines: drives `raft`, applies, opens and closes the doors |
| `cluster/files.rs` | Its disk thread, and what is read at start |
| `cluster/net.rs` | Its connections to the other two |
| `cluster/pace.rs` | How long a leader [rests for a follower](replication.md#letting-a-follower-catch-up) |
| `cluster/status.rs` | The thread that answers the status port |
| `gateway.rs` | Connections: login, reading orders, writing replies |
| `server.rs` | Opening the log and starting the threads |

[Three machines](replication.md) have their own threads in place of the engine thread.

**Read `Market::commit` first.** It is the whole order of work: encode the waiting commands, append them to the log, apply them with the times the log returned, then publish. Nothing is published before `append` returns, and if it fails, nothing ever is.

### Threads and queues

```
connection reader --+
connection reader --+--> queue (4,000) --> engine thread --> log
connection reader --+                           |
                                                v
                              one stream per account, one for the feed, one for the door
                                                |
                                   connection writers read from these
```

**One engine thread** owns the log and the engine. It takes one command, then whatever else is already waiting, up to 4,000, and saves them together. It never waits for more, so a lone order is not delayed. The queue holds as many as a batch does: with a shorter one, a larger batch limit [changed little](benchmarks.md#bigger-batches). The largest command takes 57 bytes in a batch, so a full one stays far inside the 4 MiB a batch and a frame may hold.

**Two threads per connection:** a reader and a writer.

**A writer has no queue of its own.** A stream keeps every message already framed as a SoupBinTCP packet, and each writer remembers the number it has reached. It copies at most 64 KiB, lets go of the lock and writes. So a slow reader holds up only itself, and a reconnect is the same code as a live connection, starting further back.

**The streams live in memory** and grow with the log. A restart rebuilds them by replaying it. The stream of a person's bot account is made when they join. The engine thread only adds to streams, so a web service that stops reading never makes it wait.

### The private door

[The design](stage-2-people.md#how-the-two-programs-talk) says what goes through it. `Market::route` decides who hears what, from the command and what the engine answered, so a replay after a restart builds the same door stream.

**Keys** are held in `keys.rs`, only in memory. A login compares the SHA-256 of the offered key with the stored one, looking at every byte whatever the first difference is, so the time taken says nothing about how close a guess was. SHA-256 comes from the `sha2` crate, the usual one in Rust. A bot is checked and recorded under one lock, so a key taken away at the same moment cannot slip past it.

### Limits

| What | Limit | Beyond it |
|---|---|---|
| Commands waiting for the engine | 4,000 | Readers stop reading, and TCP slows those clients down |
| A packet from a client | 1,024 bytes | The connection is closed |
| Connections not yet logged in | 32 | The oldest is closed |
| Connections per account | 4 | The login is refused |
| Door connections | 1 | The login is refused |
| Feed connections | 16 | The login is refused |
| Time to log in | 10 seconds in all | The connection is closed |
| Time without a whole packet from a client | 15 seconds | The connection is closed |
| Time a write can be stuck | 15 seconds | The connection is closed |

A client should send a heartbeat every second, as SoupBinTCP says. The server does the same.

### Where the design says nothing

| Case | What the program does |
|---|---|
| "Refuses clients that send faster than they are answered" | It stops reading from them while the queue is full. A client that never reads its replies is closed when a write has been stuck for 15 seconds |
| Who may read the feed | One separate username and password from the config |
| Session name | `OB` and the trading day, the same on every port, and the same after a restart |
| Connections from before midnight | Each has its own limit by day, so they do not block the new day's. One that stays is closed after 15 seconds |
| A login asking for number 0 | Starts at the latest message, as SoupBinTCP says |
| A login asking for a number not yet reached | Starts at the next one, and the reply says so |
| Bytes that are not OUCH, data sent to the feed, a second login | The connection is closed |
| Closing the market | Only at the change of day |
| OUCH's start of day message | Not sent |
| An accepted order's state | Always "live", even if it fills or is cancelled at once. The messages that follow say what happened |
| The log fails | Every connection is closed and the program exits with an error |
| The door sends a request it may not make, or bytes that are not one | The door is closed |
| A `Key` or `KeyOff` for an account nobody has joined | Accepted |
| A reply for a door account nobody has joined | Only the door hears it |

Times come from the computer's clock. If it goes back within a day, the log keeps the last time, and the engine is given the saved one. A command stamped after its day has ended is given the day's last moment.

## The client library

`crates/client` is the connection to the exchange that the bots and the market data service share.

| File | What it holds |
|---|---|
| `connection.rs` | Logging in over SoupBinTCP, reading packets and sending them |
| `follow.rs` | Reading one stream for as long as the program runs |
| `machines.rs` | One address or several, and which to try next. [How a client finds the leader](replication.md#how-a-client-finds-the-leader). The web service uses it too |

`follow` starts a thread that calls a function with each piece of `News`: `NewDay`, `Joined`, `Message`, `Lost` or `Failed`. To connect, and to connect again, it:

1. Logs in once asking for a message number far in the future, in whatever session is current. The answer names the session and says where its stream now ends, so the caller knows how far behind it is. A later trading day gives `NewDay`, and the stream is read from its first message. An earlier day, or a session of another kind, is `Failed`.
2. Logs in again asking for the last message it received, not the next one.
3. Checks that the same bytes come back, then passes on what follows.

Step 2 is how a replaced log of the same day is caught. A new log that has grown past the old one has a message with the next number, so asking only for that would carry on into a different market. Every message on a stream carries its timestamp, so a different history differs.

## The bots

`bins/bots` holds two programs: `openbell-bots`, which makes a market, and `openbell-load`, which measures the exchange. Both are ordinary clients. They log in over SoupBinTCP, send OUCH and read the ITCH feed, and see nothing inside the exchange.

### Running them

One command builds the programs, makes passwords, and starts the exchange, the market data service and the bots:

```bash
./scripts/market.sh
```

[`--machines`](replication.md#three-on-one-computer) as the first word starts three exchanges instead of one. Stop it with Ctrl-C. Running it again carries on from its logs: the same day where it stopped, a later day with the people's money and the bots starting afresh. It keeps its files in `target/market`, or in a folder given as the first argument. Words after the folder go to the bots, for example `--seconds 60` or `--report 5`.

To watch in a browser, start the terminal beside it and open the address it prints:

```bash
VITE_MARKET_SOURCE=live pnpm --dir web dev
```

To kill and restart the exchange under running bots, start the two by hand, from the repository folder:

```bash
cargo run --release -p openbell-bots -- prepare --market bins/bots/market.json --config /tmp/exchange.json
```

```bash
cargo run --release -p openbell-exchange -- --config /tmp/exchange.json --logs target/exchange
```

```bash
cargo run --release -p openbell-bots -- run --market bins/bots/market.json --config /tmp/exchange.json
```

### Two config files

| File | Holds | In git |
|---|---|---|
| [`market.json`](../bins/bots/market.json) | Five invented stocks, their starting prices, and each bot's role and play money | Yes |
| `exchange.json` | The [exchange's config](#the-config-file), made from it by `prepare` with new random passwords | No |

No password is written in the repository. The bots read the money and shares they start with from `exchange.json`, the same file the exchange deposited them from. `prepare` refuses to overwrite a file, because a log only opens with the setup it was started with.

### The files

| File | What it holds | Touches sockets or clocks |
|---|---|---|
| `portfolio.rs` | One bot's cash, shares, waiting orders and unanswered requests | No |
| `view.rs` | The books and last prices, rebuilt from the feed | No |
| `maker.rs`, `taker.rs` | The decisions | No |
| `bot.rs` | A portfolio with one of the two strategies | No |
| `health.rs` | What is counted while they run | No |
| `rng.rs` | A small random number generator with a seed | No |
| `config.rs` | The two config files, and the team of bots they describe | Files |
| `run.rs` | The loop that ties them together | Yes |

**Read `Maker::step` and `Portfolio` first.** A strategy is given the view and its portfolio, and returns the requests to send. It never reads a clock: one call is one step, and `run.rs` makes ten calls a second. So the same seed and the same inputs give the same orders. With a real exchange the inputs arrive at slightly different moments each time, so two live runs differ.

### How the bots decide

**A maker**, on each step and for each stock, acts one time in three, so the three makers do not move together:

1. It moves its fair price by up to 2 cents at random, then an eighth of the way to the last trade, then slightly toward the stock's starting price. It never goes more than 10% from that.
2. It [leans](finance.md#how-our-bots-trade): 1 cent for every 500 shares above or below what it started with, up to 20 cents.
3. It wants five bids and five asks, starting 2 cents from that middle and 2 cents apart, with more shares further out.
4. An order within 1 cent of a wanted price is left alone, unless little of it remains. Others are replaced, missing ones entered and extra ones cancelled.

**A taker** acts on each stock about one step in twelve. It buys or sells at random, leaning toward buying when it holds less than it started with. Most orders are 10 to 200 shares, some 500 to 1,500. Each is immediate-or-cancel, priced at the best offer or up to 3 cents past it.

Prices come only from the feed. The exception is the starting price in `market.json`, which keeps a market of bots watching each other from wandering away.

### Money and shares

The exchange refuses an order the account cannot afford, and a bot should never cause that. `Portfolio` counts what every waiting and unanswered order could cost.

**A replacement is the subtle case.** Say a bot has bid $100 for 50 shares and replaces it with a bid of $50 for 100 shares. Before the replacement arrives, 49 shares may fill at $100. The replacement is then for 51 shares at $50, and the total spent is more than either order alone. So `extra_cost` sets aside the worst case.

### Replies, and connecting again

Replies are the only way a bot learns what happened. Each changes the portfolio, and one that cannot be true, such as a fill of an unknown order, stops the program.

A request stays in `unanswered` until its reply arrives. The [client library](#the-client-library) reconnects. Then the bot:

1. Reads its replies up to where they ended when it returned.
2. Sends the unanswered requests again, unchanged, with the same numbers.
3. Decides nothing new until its replies and the feed have both caught up.

The [engine ignores a number it has handled](stage-2-exchange.md#how-orders-come-in), so step 2 is safe whether or not the request arrived the first time. A restarted bot program starts from message 1 and rebuilds its cash, shares, orders and next number from its own replies.

On a new trading day each bot starts again from the config's money and shares, with no orders, as the exchange does. A bot decides nothing until its own replies and the feed are on the same day.

If the exchange no longer has what the bot has already received, its log was lost, and the bots stop. They also stop on a wrong password, or if the exchange is on an earlier day than before.

### Threads

Each connection has a thread that only reads. All of them send what they hear down one channel to one thread, which owns the bots, decides and writes. Nothing else touches a bot, so there are no locks in the decision code.

### The load test

```bash
cargo build --release -p openbell-exchange -p openbell-bots
```

```bash
./target/release/openbell-load --rates 1000,50000 --clients 2,32 --seconds 10
```

For each number of clients and each rate it starts a fresh exchange on free ports with a temporary log, sends new orders, prints one row and checks the result. With `--machines 3` it starts [three machines](replication.md), sends to the one that leads and checks the leader's log. [The results](benchmarks.md#the-exchange-under-load) are in the benchmarks page.

| File | What it holds |
|---|---|
| `load/timing.rs` | The timetable, the delays and the percentiles |
| `load/drive.rs` | The clients: one thread sends and one reads, for each |
| `load/exchange.rs` | Starting and stopping the exchange program |
| `load/cluster.rs` | With `--machines 3`: starting three and finding the leader |
| `load/check.rs` | Replaying the log and comparing it with what the clients heard |

**The timetable is fixed before the run starts.** Order number `n` is due at a known moment, whatever the exchange is doing. A sender that is held up sends the late orders at once, and each delay is counted from when the order was due, not from when it left. Otherwise a stall would stop the sender too, and the orders that should have suffered it would never be measured.

**The checks**, made from the log after the exchange is stopped:

- The log has every order once, and each client received every reply the log produces.
- Each account's cash and shares match what its replies add up to, and the totals match the deposits.
- The feed received is the one the log produces, and the stage 1 replay rebuilds the engine's books from it.

`check.rs` replays the log with the engine. It is the only part of the package that looks inside, and the bots do not use it.

## The web service

`bins/web` is the program between a person's browser and the exchange. [What it does](web-service.md) lists its routes and messages.

| File | What it holds | Touches sockets or the database |
|---|---|---|
| `portfolio.rs` | One account's cash, shares, orders, trades and clicks, worked out from its replies | No |
| `price.rs` | The limit of a "buy now" or "sell now" | No |
| `throttle.rs` | 10 requests a second | No |
| `json.rs` | What is sent to pages | No |
| `secret.rs` | Random tokens and keys, and their hashes | Random numbers only |
| `config.rs` | The settings file | Files |
| `desk.rs` | Everything shared: the portfolios, the clicks on their way, the pages to tell | No |
| `door.rs` | The one task that talks to the door | Both |
| `link.rs` | One SoupBinTCP stream, followed from machine to machine | Sockets |
| `feed.rs` | The books from the public feed, for best prices | Sockets |
| `api.rs` | The routes, cookies and errors | Both |
| `machines.rs` | Asking each machine how it is, and working out who leads and the last takeover | Sockets |
| `github.rs` | The two calls to GitHub | Sockets |
| `db.rs` | Every query | Database |
| `live.rs` | One page's WebSocket | Sockets |

**Read `portfolio.rs`, then `door.rs`.** `Account::hear` takes one reply and changes the account, or says that the reply cannot be true. `Clerk` in `door.rs` is the only thing that writes to the exchange.

**One task, so no two orders get the same number.** A route does not send anything itself. It puts an `Ask` on a channel and waits for the `Answer`. The clerk takes one at a time, checks the click, picks the number and writes. It also applies the replies, so a check and a send cannot be split by a reply arriving.

**The lock is never held while waiting.** `desk.ledger()` is an ordinary mutex, used for a few lines at a time and dropped before any `await`. Holding it across one would let a slow socket stop every request.

**Channels for pages.** A `broadcast` channel gives each open page its own place in a shared queue of fixed size. A slow page falls off the back and is told to read the portfolio again. A `watch` channel holds only the newest exchange status.

**Parity carries the account's kind.** A browser account is even and its bot's is the next number, so `owner` is `account & !1`.

**The crate forbids unchecked arithmetic and floating point**, like the engine.

## The tests

| File | What it checks |
|---|---|
| `frame.rs`, at the bottom | Clean endings and cut-off files |
| `crates/protocol/tests/itch.rs` | Each decoded and encoded type against bytes built from the spec, plus random input |
| `crates/protocol/tests/ouch.rs`, `soup.rs` | Every field at its position in the spec, the three outcomes, login padding, packets cut anywhere, and random input |
| `lib.rs` in `crates/book`, at the bottom | Freed positions are reused |
| `crates/book/tests/book.rs` | Each book action, each refusal, and the old bugs from [lessons](lessons-from-v1.md) |
| `crates/book/tests/matches_slow_book.rs` | Random actions give the same result as a slow book that keeps a plain list |
| `hash.rs` in `crates/book`, at the bottom | The hash gives its published values |
| `crates/engine/tests/suite/rules.rs` | The example in the design, each rule, and the old bugs |
| `crates/engine/tests/suite/matches_reference.rs` | Random days against a second, slow engine, with the money, replay and feed checks |
| `crates/engine/tests/suite/commands.rs`, `replay.rs` | The command bytes, and the fingerprint, including one pinned value |
| `bins/replay/tests/market.rs` | Hand-built messages through each rule, and the state hash, including one pinned value |
| `bins/replay/tests/replay.rs` | The real program, run on small files it creates |
| `bins/marketdata/tests/viewer.rs` | Pacing, sampling, grouping and commands, with time given by the test |
| `bins/marketdata/tests/wire.rs`, `options.rs` | The messages against shared examples, command line words and origins |
| `bins/marketdata/tests/service.rs` | The real service on a small generated file, over a real WebSocket |
| `bins/marketdata/tests/live.rs` | The live board and watchers on feed bytes from a real engine, with time given by the test |
| `bins/marketdata/tests/live_service.rs` | The live service against the real exchange: late and slow viewers, a kill and restart, a lost log, an earlier day, a change of day |
| `bins/marketdata/tests/measure.rs` | Delay and viewer count, [measured](benchmarks.md#the-live-feed-to-viewers) only when asked for |
| `crates/protocol/tests/status.rs` | The status line, and everything that is not one |
| `bins/web/tests/suite/machines.rs` | Who leads and the takeover, with time given by the test, and `/api/machines` |
| `crates/client/tests/follow.rs` | Reconnecting to pretend exchanges, finding the one that leads, following a later day, and refusing an earlier one or a different history |
| `bins/web/tests/suite/cluster.rs` | Three real machines with the bots, web service and market data service on them, the leader killed or frozen, also at midnight. Each client is compared with the exchange's streams from message 1. One test watches a killed and a frozen leader through `/api/machines` |
| `crates/sequencer/tests/log.rs` | The file byte for byte, numbering, times, headers, limits, locking, and saving, removing and reading batches |
| `crates/sequencer/tests/ballot.rs` | The ballot byte for byte, every cut and flipped bit, and what it refuses to save |
| `crates/sequencer/tests/upgrade.rs` | Version 1 files built byte by byte, whole, cut and damaged |
| `crates/sequencer/tests/damage.rs` | A real file with an opening cut at every byte, every bit flipped, and damaged lengths |
| `crates/sequencer/tests/crash/` | A pretend disk with power failures and failing calls, fixed cases and random ones |
| `crates/sequencer/tests/process.rs` | Real processes: a writer killed at random moments, and a second opener |
| `bins/exchange/tests/suite/trading.rs` | Real clients against the real program: trading, every kind of reply, the feed, logins and resuming |
| `restart.rs`, `config.rs` in the same folder | The same state after a restart, logs that must be refused, and config mistakes |
| `hostile.rs` | Bad bytes, silent, slow and flooding clients |
| `failures.rs` | A disk that stalls, fails or refuses a write, a clock that goes back, and orders waiting at midnight |
| `door.rs` | Every rule of the private door and of bot keys |
| `upgrade.rs` | Starting on a version 1 log: the same replies, feed and door stream, also from an earlier day |
| `days.rs` | Changes of day: balances carried over, disk failures at every step, and kills around midnight |
| `crash.rs` | The program killed under load, again and again |
| `bins/bots/tests/suite/portfolio.rs`, `decisions.rs` | What a bot thinks it can spend, and what makers and takers do, without sockets |
| `simulation.rs` in the same folder | The real bot code against the real engine in memory, with late replies: 30 minutes of steps, tight budgets, and the same seed twice |
| `reconnect.rs` | A pretend exchange that hangs up, to see exactly what a bot sends when it returns |
| `live.rs`, `load.rs` | Bots and the load test against the real program, including a kill and restart |
| `bins/web/tests/suite/portfolio.rs`, `trading.rs`, `login.rs`, `keys.rs`, `security.rs`, `away.rs`, `units.rs`, `crash.rs` | The web service. [What they cover](testing.md#tests-for-the-web-service) |
| `bins/bots/tests/check.rs` | The load test's log check on a log written by hand |
| `benches/` in `crates/book`, `bins/replay` and `crates/sequencer` | How long the book, the replay path and an append take. See [benchmarks](benchmarks.md) |

The two benchmark files share a small random number generator, `benches/common/random.rs` in `crates/book`, so that every run builds the same input. `iter_custom` lets a benchmark time only the part it cares about and put the book back afterwards.

`proptest!` runs a test many times with random input. If one fails, it searches for the smallest input that still fails and prints that.
