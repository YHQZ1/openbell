# Stage 2: a working exchange

**Status:** draft, waiting for the owner to read it. Nothing here is built yet.

Stage 1 replays what happened on someone else's exchange. Stage 2 makes our own: orders come in, buyers and sellers are matched, and everyone is told.

**The claim we want to prove:** stop the exchange at any moment, replay its log, and get back exactly the same state.

It runs on one machine. Surviving the loss of a machine is stage 3.

## One order, from start to finish

Asha has $10,000. The cheapest seller wants 200.02. Asha sends "buy 30, pay at most 200.05".

1. **Gateway.** Asha's program is logged in. The gateway reads the bytes and checks that they form a real message.
2. **Sequencer.** The order gets the next number, say 5,001, and the current time.
3. **Log.** Order 5,001 is written to disk, and we wait until the disk confirms it.
4. **Engine.** It sets aside $6,001.50, the most the order can cost. Then it matches: 30 shares at 200.02 cost $6,000.60. The unused $0.90 is free again.
5. **Replies.** Asha hears "accepted", then "30 bought at 200.02". The seller hears "30 sold". The public feed shows the trade without names.

Nobody hears anything before step 3 is finished. If the power fails earlier, the order was never confirmed, and Asha's program can safely send it again.

## How orders come in

Programs use **OUCH 5.0**, Nasdaq's order format, over **SoupBinTCP**, which adds login, heartbeats and resuming after a disconnect.

| Message | Meaning |
|---|---|
| Enter | A new order |
| Replace | Swap an order for a new price or size. It goes to the back of the line |
| Cancel | Shrink an order, or take it back. Shrinking keeps its place |

Two kinds of order, by how long they last:

- **Day:** whatever does not trade at once waits in the book until the close.
- **Immediate or cancel (IOC):** whatever does not trade at once is cancelled.

**Sending twice is safe.** Each account numbers its requests upwards. The engine ignores a new order whose number is not higher than the last one it handled for that account. This check lives in the engine, so it also works after a restart.

**Missed replies are not lost.** Replies to each account are numbered too. After a disconnect, the program asks to continue from the next one it needs.

**The gateway decides very little.** It refuses bad logins, unreadable messages and clients that send faster than they are answered. Every other refusal, such as "not enough money", is the engine's. That way each refusal is also numbered, saved and repeatable.

## How orders are matched

The engine takes one message at a time, on one thread.

1. Check it: known stock, trading is open, sensible size and price, enough money or shares.
2. Set aside what it could cost.
3. While the other side has an order at an acceptable price, trade with the **first order in line at the best price**. The price is the waiting order's.
4. Put the rest in the book (day) or cancel it (IOC).

The order book from stage 1 is reused as it is.

**Every accepted order has a known fate.** Shares filled, cancelled and still waiting always add up to the original size.

**Money rules:**

- Buying sets aside cash. Selling sets aside shares. You cannot use either twice.
- Nobody can go below zero, so there is no borrowing and no selling of shares you don't have.
- Money and shares change hands at the moment of the trade. In the real US market this happens one business day later, through a clearing house.
- No fees yet.

**Trading with yourself is prevented.** If your new order would meet your own waiting order, the older one is cancelled. Otherwise one person could fake activity by trading with themself.

**Replacing an order** follows the OUCH rules. The new size counts shares already filled. If the new details are invalid, the original is cancelled. If there is not enough money, we refuse the change and keep the original.

## The log

**It stores what came in, not what happened.** The engine always does the same thing with the same input, so results can be worked out again. There is one truth and nothing to keep in agreement with it.

So everything that affects the engine must be in the log, including adding a stock, creating an account, depositing play money, and opening and closing the market.

**Writing in batches.** Waiting for the disk is slow. While one write is being confirmed, new messages collect, and they all go in the next write. The busier it gets, the bigger the batches.

Each batch carries its length, a checksum and the numbers of its messages. The next batch is written only after the last one is confirmed, so a crash can damage only the final batch.

| On restart we find | What we do |
|---|---|
| Every batch is good | Replay them all |
| Only the final batch is damaged | Cut it off |
| A damaged batch with good ones after it | Refuse to start, because confirmed orders may be lost |

If the disk reports an error, the exchange stops. Carrying on would mean confirming orders that may not be saved.

**One limit:** a final batch that was confirmed and later damaged by a faulty disk looks the same as an unfinished one. One machine cannot tell them apart. Three copies can, in stage 3.

**New engine, old log.** Changing the matching rules changes what an old log means. Each log file covers one trading day and names the rules version it was written with. The engine refuses a log from another version.

## How we prove it

| Question | How we check |
|---|---|
| Does it match correctly? | Run the same random orders through the engine and a slow, simple version. Compare after every message |
| Does replay give the same state? | Fingerprint the state after every message, live and on replay. They must agree at every step, not only at the end |
| Is it the same on every computer? | One recorded log with a fixed fingerprint, checked on the Mac and on Linux |
| Is a confirmed order ever lost when the program dies? | Kill it at random moments under load, restart, and look for every confirmed order |
| And when the power fails? | Tests use a pretend disk that forgets anything not confirmed. Killing a program does not test this, because the operating system still finishes the writes |
| Does money appear or vanish? | Total cash and shares change only by deposits |
| Is the public feed right? | Feed it to the stage 1 replay tool. Its books must match the engine's |

The fingerprint covers the books, balances, each account's last request number and every reply sent.

The engine may not read the clock, use random numbers or depend on the order of a hash map. Where the linter can enforce that, it will.

## What you will see

**First part: the exchange and its bots.** Bots log in over OUCH and trade with each other. Market makers keep offering to buy and sell, and takers trade against them. The terminal shows our own exchange live instead of a recording. This data is ours, so a public demo can use it.

The feed is ITCH over SoupBinTCP. That reuses what we already have and cannot lose messages. Multicast comes in stage 4, when it starts to matter.

**Second part: people.** A landing page, login with GitHub, buying and selling in the terminal, a portfolio page, and keys for your own bots. Watching never needs a login. This part gets its own short design first, because it adds user accounts and a database.

## Choices for you

Each has my recommendation. Say what you would change.

1. **One program for now.** Gateway, sequencer and engine are separate crates but run as one program. Splitting them over the network gains nothing until there is more than one machine. The [architecture](architecture.md) shows them apart, which comes in stage 3.
2. **No true market orders.** "Buy at any price" can be filled at a terrible price when few people are selling. The terminal's Buy button will send an IOC order with a limit 5% past the best price. This also removes the version one bug where market orders waited in the book at price 0.
3. **No borrowing and no short selling.** Selling shares you don't own needs rules about lending and risk that teach us little about the core.
4. **The older order is cancelled when you would trade with yourself.** Nasdaq offers several choices. This one is the simplest to explain.
5. **Bots before people.** The hard part is proved before we add logins.

## Build order

1. Agree the types that the parts share: messages into the engine and results out.
2. At the same time: OUCH and SoupBinTCP, the engine, and the log.
3. Join them into one program, with restart and crash tests.
4. Bots, and the first load test.
5. Our own feed in the terminal.
6. Design and build the part for people.

## Left out

Auctions, price bands and automatic halts, fees, hidden orders and the separate ledger are stage 5. Copies on other machines are stage 3.

## Done when

- [ ] Replaying the log gives the same fingerprint at every message, on Mac and Linux.
- [ ] The engine agrees with the slow version on random orders.
- [ ] No confirmed order is missing after killing the program at random moments, or after a simulated power failure.
- [ ] Cash and shares balance after every test.
- [ ] The public feed rebuilds the same books.
- [ ] Bots trade with each other and the terminal shows it live.
- [ ] A person can log in and trade in the browser.
- [ ] Every stage 2 bug in [lessons from version one](lessons-from-v1.md) has a test.
