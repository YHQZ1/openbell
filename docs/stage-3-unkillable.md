# Stage 3: unkillable

**Status:** approved by the owner on 2 January 2027, with all [four choices](#the-four-choices) as recommended. Finished the same day, and released as v0.3.0.

Today the exchange survives its program being killed. It does not survive losing its machine: one dead disk loses the day. Stage 3 runs three copies, so that any one of them can die during trading.

**The claim we want to prove:** kill any one of the three machines at full load. Trading resumes by itself within 2 seconds, no confirmed order is lost, and none happens twice.

## One order, with three machines

The machines are A, B and C. A is the **leader**: the only one that takes orders. B and C are **followers**.

Asha sends "buy 30, pay at most 200.05".

1. **A numbers it.** It becomes message 5,001, with the current time.
2. **All three save it.** A writes it to its own disk and sends it to B and C at the same time.
3. **Two disks are enough.** As soon as any two of the three have saved it, message 5,001 is **committed**: it can no longer be lost.
4. **A matches it and answers Asha.** As today, nobody hears anything before this point.
5. **B and C match it too**, a moment later. The engine has no randomness, so they reach the same trades, balances and replies.

Waiting for two of three, and not all three, means that one slow or dead machine holds nobody up.

## When the leader dies

1. A sends B and C a sign of life every 50 ms. When it dies, the signs stop.
2. After a short random wait, between 300 and 600 ms, B asks C for its vote. The waits are random so that they rarely ask at the same moment.
3. C votes for B only if B's log is at least as complete as its own.
4. With two votes of three, counting its own, B is the new leader. It commits one empty message of its own before it takes any order.
5. Asha's program reconnects to B and asks for its replies from where it stopped. B has the same replies with the same numbers, because it matched the same messages.

**Why nothing is lost.** A committed order is on two machines. A new leader needs two votes. Any two pairs out of three machines share at least one, and that machine refuses to vote for a log that lacks the order.

**Why nothing happens twice.** An order that Asha is unsure about can be sent again. Its request number is in the log, so the new leader ignores the second one. This already works today for a restart.

## When the old leader comes back

A may have been cut off from the network and not dead. It still thinks it leads. This is called **split brain**, and it is the classic way to lose money with copies.

- Every leader has a **term**: 1, 2, 3 and so on. Each election starts a higher one. A machine ignores anyone with a lower term than it has seen.
- Alone, A cannot reach two disks, so it can confirm nothing.
- If A hears from neither B nor C for 600 ms, it stops leading and disconnects its clients.
- When A is back, it finds the higher term and becomes a follower. Messages at the end of its log that were never committed are removed and replaced by B's. Nobody was told they had happened.

This set of rules is **Raft**, a published and widely used algorithm ([paper](https://raft.github.io/raft.pdf)). We [chose it](decisions/0004-raft-not-etcd.md) before stage 1. We add one of its known extensions: a machine first asks whether it *could* win before it starts a term, so one with a bad connection does not keep interrupting a healthy leader.

## What changes in the exchange

```
           bots, web service, market data
                        |
              whichever machine leads
                        |
   +--------------------+--------------------+
   |                    |                    |
 machine A            machine B            machine C
 gateway              gateway (closed)     gateway (closed)
 log  <-------------> log  <-------------> log
 engine               engine               engine
```

- **The same program runs on each machine.** Only the leader opens its doors to clients.
- **The engine and the matching rules do not change.**
- **The log file gets a second version.** Each batch also records its term, and the uncommitted end can be removed.
- **At start, a machine applies only what is known to be committed.** Today it replays its whole log at once. With copies, the last messages may not have been committed, so it waits to hear from a leader.
- **Each machine also saves its term and its vote** before it answers. Otherwise a restart could make it vote twice in one election.
- **Clients get a list of addresses** and try each until one answers. This covers the bots, the web service and the market data service. A killed leader closes its connections, so they move at once. A **frozen** one says nothing, and they wait 3 seconds before leaving it, so a freeze misses the 2-second goal. A shorter wait would leave a leader that is only slow.

### Midnight

Today one machine notices midnight and writes the next day's file by itself. With three, only the leader looks at the clock. It puts "the new day starts" in the log like any other message. Once that message is committed, each machine works out the opening for itself, with everyone's cash and shares carried over, and starts its own new file. Message numbers carry on across days, because Raft compares logs by number. If the leader dies at that moment, the message is either committed, and all of them change day, or it is not, and the next leader sends it.

### Time

The leader stamps each message. A new leader's clock may be a little behind the old one's, so time never goes back: it uses the last message's time until its own clock passes it. The log already does this.

### Checking that the copies agree

With its signs of life the leader sends the number of a recent message and the engine's fingerprint after it. A follower whose fingerprint differs stops at once and says so. That would mean a bug in the engine or damaged memory, and carrying on would hide it. Reading the fingerprint of a big book takes time, so the copies compare every 10,000 messages and at the start of each leader's term.

## When a disk lies

A disk can lose something it said it had saved. [One machine cannot tell](log-format.md#what-the-checks-cannot-see) a damaged last batch from an unfinished one, so it cuts both. With copies, that cut could remove an order this machine helped to commit, and its vote could then elect a leader that never had it. Plain Raft does not cover this; research on it is [published](https://www.usenix.org/conference/fast18/presentation/alagappan).

Our rule is simple and careful:

- A machine that had to cut its log, or lost it, is **unsure**. It does not count towards a majority, in votes or in saving, until a leader that is [provably current](#when-an-unsure-machine-counts-again) has brought it up to date.
- **One exception:** if all three are present, they may elect the one with the most complete log, even if some are unsure. This is what gets us going again after the power fails for all three at once.

**What this costs.** If one machine is unsure and another is dead, trading stops until the dead one is back. It protects against one damaged disk at a time, not two.

## How we prove it

A bug here may need five things to go wrong in one exact order. Killing real programs would almost never find it. So the **simulator comes first**.

`crates/sim` runs three machines, their disks, the network between them and some clients inside one ordinary test. Nothing is real, including time, and a single number, the **seed**, decides everything that happens. A failure found once can be repeated exactly, as often as needed.

| It can | |
|---|---|
| Machines | Kill, restart and freeze them, and make their clocks wrong |
| Network | Lose, delay, repeat and reorder messages, and cut off any machine, in one direction or both |
| Disks | Fail a write, lose what was not saved at a power cut, and damage one machine's log |

After every step it checks:

- No term has two leaders.
- What is committed never changes or disappears.
- Every confirmed order is in the log exactly once.
- Engines at the same message have the same fingerprint.
- Cash and shares add up to the deposits.
- Once the faults stop, trading resumes.

**Who checks the simulator?** We plant well-known mistakes, such as voting twice after a restart or counting an unsure machine. A simulator that misses one is not good enough yet.

Then the real thing: three real programs, real connections, and the leader killed again and again under load.

## Limits

- **All three run on one Mac for now.** That tests the program and not the hardware: they share a disk, a power supply and a fan. Separate machines come with stage 4.
- **Speed on one Mac says little.** Three copies wait for the same disk. We measure how long a takeover lasts, and leave other numbers to stage 4.
- **Two dead machines stop trading.** With one left, nobody can know whether it has everything.
- **A leader with a clock far ahead could end the day early.** Followers warn when their clock differs from the leader's by more than a second.
- **The web service, the market data service and Postgres stay single.** None of them owns money, shares or orders. If one dies, it is started again and reads what it missed. If the disk with Postgres is lost, so are the logins.
- **Machines trust each other.** The connections between them are for a private network and are not encrypted.
- **It does not protect against a bug in the engine.** All three would make the same mistake.

## The four choices

1. **Write Raft ourselves, or use a library?** *Recommended: ourselves.* For a company the usual answer is a library, and [openraft](https://crates.io/crates/openraft) is maintained, with 0.10.2 released in November 2026. [raft-rs](https://github.com/tikv/raft-rs) is the core behind TiKV, but its last published version is from March 2023. Ours is the better choice here because learning this is the point, it must work with our own log and the rule for damaged disks, and we need only a small part: always three machines, with no changes of membership. The risk is a subtle bug, which is why the simulator comes first. If it keeps finding problems we cannot fix, we switch.
2. **The whole exchange on each machine, or separate programs?** *Recommended: whole.* The [architecture](architecture.md) planned separate gateways, sequencers and engines. That means more connections and more ways to fail, for no gain at our size. Stage 4 can split them if the numbers ask for it.
3. **If only one machine is left, stop or carry on?** *Recommended: stop.* Carrying on could lose confirmed orders or let two leaders trade. Stopping is annoying, and losing someone's trade is worse.
4. **A page that shows the three machines?** *Recommended: yes, a small one.* It shows who leads, how far each has got and the last takeover, so that you can kill one in a terminal and watch. It only shows things: a button that kills the exchange does not belong on a web page.

## How the parts connect

Fixed before building, so that the parts can be built at the same time.

### Three parts

| Part | Does | Never does |
|---|---|---|
| `crates/raft` | Decides: who leads, what to send, save, remove and commit | Touch a file, a socket, a thread, the real clock or real randomness. It knows nothing of the other crates |
| `crates/sequencer` | Keeps the log files and the ballot on disk | Decide anything |
| `bins/exchange` | Carries out what `raft` decides, with the files and connections | Decide who leads |

`crates/sim` drives `crates/raft` in place of the exchange.

### Words

- **Mark:** a term and a message number. The end of a log is a mark. Logs are compared by term first, then number.
- **Batch:** the messages saved with one sync, all of one term. It is saved, sent and removed **whole**, and a follower saves it exactly as the leader made it, times included. A cut therefore always falls between batches.
- **Ballot:** what a machine must remember besides its log: its term, who it voted for in that term, and whether it is unsure.

### What `crates/raft` is told, and what it asks for

It is told: the time has passed, a message arrived, these entries are waiting, this save finished. It answers with things to do, in order:

- save the ballot
- remove the log from a number on
- save a batch
- send a message
- everything up to this number is committed
- we lead now, or we no longer do

Anything sent that depends on a save waits for that save to finish. `raft` keeps the marks of the log but not the messages in it, so that a full day does not sit in memory twice.

### What the log promises

- Every batch holds its term. A new file records the mark just before its first message, and numbers carry on from there.
- The opening of a day is stored at the start of its file, without message numbers. Each machine works it out from the same messages, so it is never sent. It is stamped with the time of the message that starts the day, because a machine's own clock would make the copies differ.
- The message that starts a day is the last of its batch, because the new file begins after it.
- The files together are one log. A file always begins right after the message that starts its day, on every machine. Messages a follower had already saved beyond it are copied into the new file.
- Removing from a number on is synced before anything is written in its place.
- When opening a file means cutting its end, the caller hears about it **before** the cut. It saves "unsure" first, or a second crash would forget that anything was lost.
- The ballot is replaced in one step and has a checksum. A missing or damaged ballot means unsure. So does a good ballot whose log is missing, which the log cannot notice by itself: the exchange checks it.
- Days that one machine ended by itself are never sent to another machine, and neither is an opening. A machine that needs them asks for a healthy machine's folder to be copied to it.

### When an unsure machine counts again

A machine that lost its disk has also forgotten its term, so a delayed message from a leader long gone would look current to it. It becomes sure only when its log reaches the end of a leader's log, including the empty message of that leader's own term, and both of these are true:

- It sent a fresh random number, and the leader returned it after hearing, since then and in the same term, from the third machine.
- The third machine is sure, or this machine voted for that leader itself since it became unsure.

It saves the new ballot before it counts. A brand new machine is unsure too, so three new machines start through the "all three present" exception. In that exception, a candidate needs all three votes.

The design first let the vote alone be enough. Building it showed that a delayed request for a vote could then do the same harm as a delayed message from a leader. That gap and two smaller ones are in [the Raft page](raft.md#where-the-design-needed-more), each with a test.

## Order of work

1. The simulator and the Raft rules, which contain no threads, files, clock or network, so that the simulator can drive them.
2. Version 2 of the log file, at the same time.
3. Join them in the exchange, with real connections between three programs.
4. Clients that find the leader.
5. Kill real leaders under load, and measure.
6. The page.

## Left out

Adding or replacing a machine while trading, moving the lead on purpose, snapshots of the engine, upgrading without a stop, copies in different cities, and replicating Postgres.

## Done when

- [x] A million simulated runs, with machines, network and disks failing, break none of the checks above.
- [x] The simulator catches every well-known Raft mistake we plant.
- [x] Killing the real leader 1,000 times under load loses no confirmed order and repeats none.
- [x] In those kills, 99 in 100 takeovers take less than 2 seconds.
- [x] A machine that was away, or lost its log, catches up by itself.
- [x] Midnight is right while the leader is being killed.
- [x] A person trading in the browser sees a short pause, and their portfolio stays right.
