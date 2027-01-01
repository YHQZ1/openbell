# The Raft rules and the crash simulator

How `crates/raft` decides, how `crates/sim` tries to break it, and what that does and does not show. Why there are three machines at all is in the [stage 3 design](stage-3-unkillable.md). The algorithm is [Raft](https://raft.github.io/raft.pdf); Figure 2 of the paper is the best companion to this page.

The [exchange on three machines](replication.md) drives these rules, as the simulator does.

## The shape

`crates/raft` is a state machine. It touches no file, socket, thread or clock, and gets its randomness from a seed. The **driver** (the simulator now, the exchange later) tells it four things:

| Call | Meaning |
|---|---|
| `tick(now)` | Time has passed. `now` is in milliseconds and never goes back |
| `receive(now, from, message)` | A message arrived |
| `propose(now, count)` | This many orders are waiting to be numbered. Ignored unless we lead |
| `saved(now, ticket)` | Every save up to this ticket is on disk |

Each call adds **actions** to a list, to be carried out in order:

| Action | The driver |
|---|---|
| `SaveBallot`, `Remove`, `Save` | Queues the write. Each has a ticket |
| `Send` | Sends the message, with the batch's messages if it names a batch |
| `Committed` | Applies everything up to this number to the engine |
| `Leading(true)`, `Leading(false)` | Starts or stops taking orders |

### What the driver must do

- **One disk queue.** Writes happen in the order given. `saved` may report several at once.
- **Never wait for a write before sending.** `raft` holds back whatever depends on one.
- **Keep the bytes.** `raft` keeps only where each batch starts and ends. A `Send` names a batch, and the driver reads it from its log, including batches still being saved. A follower that is far behind is served the same way.
- **Save the entries it was given.** `Save` says where the entries come from: one empty message, the waiting orders, or the message just received.
- **Stop on a failed write.**
- **At start,** save "unsure" before cutting a damaged end, then pass the ballot and the log's batches to `Raft::new`. A missing ballot is `Ballot::LOST`.
- **Give a new random seed at every start.** The random numbers below protect nothing if they repeat.

## The rules, and what each prevents

### Electing a leader

| Rule | Without it |
|---|---|
| A machine that hears nothing for a random 300 to 600 ms stands for election | Nothing takes over from a dead leader, or all stand at once for ever |
| It first asks whether it **could** win, changing nothing. Anyone who heard a leader in the last 300 ms says no | One machine with a bad link keeps unseating a healthy leader |
| Each election starts a higher **term**, and anything from a lower term is ignored | A leader from the past still gives orders |
| A vote is sent only after the ballot is saved | A restart forgets the vote, and one term gets two leaders |
| A vote goes only to a log at least as complete: **term first, then number** | The winner lacks a committed order |
| A leader that hears from neither follower for 600 ms stops | A cut-off leader keeps its clients for ever |

### Copying the log

| Rule | Without it |
|---|---|
| A new batch is sent while the leader saves it. The leader's disk counts only once saved | Saving and sending one after the other is slower. Counting early confirms an order that a power cut loses |
| A follower acknowledges only after saving | The same, on the follower |
| A batch says which mark it follows. A follower without that mark refuses, and the leader goes back | Logs with different pasts are spliced together |
| A follower removes entries only where they differ from the leader's, by whole batches | A delayed, shorter message removes committed entries |
| A new leader commits one empty message of its own before taking orders | It does not know what is committed, and its engine is behind |
| A leader commits only through an entry of **its own term** (paper, section 5.4.2) | An old entry on two disks is counted as safe and then overwritten |
| A follower commits only up to what the leader's messages showed it to match | It applies entries the leader never had |
| At most 8 batches are on their way to one follower | A slow follower fills the network and the memory |
| After a refusal, one batch at a time until one is accepted, and refusals of older messages are ignored | Reordered messages make the leader resend everything again and again |

### Unsure machines

A machine that cut or lost its log is **unsure** and does not count, in votes or in saving. The [design](stage-3-unkillable.md#when-a-disk-lies) says why. In the code:

- An election needs 2 votes from sure machines, or all 3 votes.
- The leader raises a follower's count only from a reply that says "sure".
- An unsure follower sends a random number with every reply. It is new for every term and every start. The leader returns it, with the end of its log at the time it first saw it, only after the **third** machine has answered a message sent later. This proves the leader was still the leader after the follower lost its disk.
- The follower then counts again once its saved log reaches that end, if it voted for this leader since it became unsure, or if the third machine is sure.
- A leader that was unsure voted for itself, so it counts once its empty message is saved.

## Where the design needed more

The design was approved with three gaps. Each has a test in `crates/raft/tests/suite/unsure.rs` that fails without the fix.

**1. An old request for a vote made a machine sure.** The design lets an unsure machine count once it has voted for a leader since becoming unsure. Machine B loses its disk and forgets its term. A copy of A's request for a vote from term 1, delayed in the network, now looks new, and B grants it. A's old first message follows. B has "reached the end of A's log" and counts again, without the orders committed in term 2. A vote from B can then elect a leader that lacks them.

The fix: a vote alone is not enough. The leader must also return the random number after the third machine has answered, as above.

**2. Old votes elected a machine that had lost its disk.** It starts again in term 0, stands for term 1, and delayed "yes" replies from the first term 1 count.

The fix: every candidacy has a random number, and only votes that return it count.

**3. Two unsure followers could stay unsure for ever.** All three elect a leader. Both followers restart before they catch up, and forget that they voted. Neither has the vote nor a sure third machine, and the leader they keep hearing never stops, so no new vote is held.

The fix: if both followers hold the leader's whole log and both are still unsure after 600 ms, the leader stops. In the election that follows they vote again.

## The simulator

`crates/sim` runs three machines with the real `openbell-raft` and `openbell-engine`, an in-memory disk each, a network and three clients, in one thread. One **seed** decides every delay, loss and fault, so a seed repeats a run exactly, as long as the code is the same.

| In `crates/sim/src` | |
|---|---|
| `world.rs` | The clock and the list of what happens next |
| `server.rs` | A machine: carries out the actions of `raft`, writes and applies |
| `network.rs`, `trading.rs` | Messages between machines, and the clients |
| `chaos.rs`, `faults.rs` | The faults |
| `ending.rs` | The faults stop, and trading must resume |
| `check.rs` | The checks |

Clients send limit orders to whichever machine they think leads. They resend the ones they have no answer for, in order, and try another machine after 400 ms of silence.

### Faults

Each seed picks how rough its run is, for one to five simulated seconds.

| | |
|---|---|
| Machines | Killed, restarted and frozen. The leader is picked on purpose. A machine can die half way through a list of actions. Clocks jump forward and run from a quarter to four times the true speed |
| Network | Messages lost, repeated, delayed by up to 3 s and so reordered. Old ones delivered again. Links cut in one direction or both |
| Disks | Writes slow or fail. A power cut or a kill loses what was not saved and may tear the next batch, which makes the machine unsure. All three can lose power at once |
| Damage | One disk loses up to 8 batches from its end, or everything with its ballot |

No second disk is damaged until the first machine counts again, because the design promises no more.

Then the faults stop: links heal, clocks run true, and dead machines start. In some runs one machine stays dead, if the other two are sure.

### Checks

They look at disks, applied entries, messages and what clients heard. They never ask `raft` whether it is right.

| Design's check | How |
|---|---|
| No term has two leaders | No two machines, or two lives of one, send an `Append` in one term |
| What is committed never changes or disappears | Every machine applies the same entry at each number. No machine removes a committed one. A new leader holds all of them. A machine that counts again holds every committed entry it had ever saved |
| Every confirmed order is in the log exactly once | A confirmation is for a committed order, and no request is carried out twice |
| Same message, same fingerprint | Compared after every message |
| Cash and shares add up | After every message |
| Trading resumes | Within 6 s of the faults stopping, a new order is confirmed, and every live machine is sure and within 20 messages of the end |

And the rules behind them, so that a mistake shows at once and not only when its damage does:

- A newly committed message has been saved by two disks while they were sure.
- A leader commits only through an entry of its own term, and takes orders only after applying one.
- A follower commits only what delivered messages showed it to match.
- A leader does not go on leading after 600 ms without hearing from either follower.

### Running it

Run many seeds, on half the cores unless `--threads` says otherwise:

```bash
cargo run --release -p openbell-sim -- run 1000000
```

Repeat one seed and see its last few hundred events:

```bash
cargo run --release -p openbell-sim -- replay 307
```

`--from` starts at another seed. A failure prints its seed, what broke and the history. `cargo test -p openbell-sim` runs 1,500 seeds and fails if a kind of fault becomes rare.

## Planted mistakes

Each was put into a copy of the code, one at a time, and seeds were run from 0. The number is the first seed that fails.

| Mistake | First seed | What the simulator reported |
|---|---|---|
| Voting before the ballot is saved, so a restart votes twice | 130970 | term 2 has two leaders: B and A |
| Granting a vote to a shorter log (comparing terms only) | 4 | C removes committed message 32 |
| Comparing logs by length, not term then number | 11 | A removes committed message 18 |
| Committing an earlier term's entry by counting | 4 | B leads term 2 and commits through 43, which is not of its term |
| The same, without the rule check | 873963 | C removes committed message 7 |
| The leader counting a batch it has not saved | 17 | message 11 was committed with 1 sure disk(s) having saved it |
| A follower acknowledging before saving | 0 | message 5 was committed with 1 sure disk(s) having saved it |
| Counting an unsure machine in saving | 0 | message 1 was committed with 1 sure disk(s) having saved it |
| Counting an unsure machine in votes | 8 | C removes committed message 12 |
| Becoming sure from an old leader's message | 97 | A counts again without committed message 5, which it once saved |
| Becoming sure by reaching any leader's end | 1 | B counts again without committed message 2, which it once saved |
| Forgetting "unsure" after a second crash | 1 | B counts again without committed message 2, which it once saved |
| Not removing a conflicting end | 2 | committed message 2 changed: A applied one of term 1 where one of term 2 was |
| Removing matching entries because of a delayed message | 1 | B removes committed message 10 |
| A leader that never steps down | 2 | A still leads after hearing from neither follower for 603 ms |
| No empty first message | 0 | B takes orders before applying a message of its own term 1 |
| Accepting an old term's message | 65 | B commits through 25 and was shown to match only through 0 |
| Accepting an old term's reply | 10475 | a machine did not catch up within 6000 ms of the faults stopping: A up term 3 unsure true messages 352 applied 352; B up term 3 un |
| A follower committing past what it was shown to match | 57 | A commits through 16 and was shown to match only through 7 |
| Gap 1 below: a vote alone makes a machine sure | 1 | B counts again without committed message 2, which it once saved |
| Gap 2 below: old votes are counted | 5808 | term 4 has two leaders: B and B |
| Gap 3 below: the leader never starts over | 866 | trading did not resume within 6000 ms of the faults stopping: A up term 1 unsure false messages 93 applied 8; B up term 1 unsure t |

The earlier-term mistake is rare as a failure: it needs a leader to die between two acknowledgements a millisecond apart. The rule check finds it almost at once. The second row for it is the same mistake with that check removed.

### What the simulator misses

Review planted 24 more. The simulator and the tests caught 9. The other 15 each passed 150,000 seeds:

- **Most only waste time,** such as standing for election while a healthy leader is talking. The simulator does not ask how well trading goes during faults.
- **A few need an exact order of events,** such as a follower losing its disk just before the leader's own save finishes.
- **One showed a line that was not needed,** which was removed.

`crates/raft/tests/suite/guards.rs` now tests the other 14 directly, and each test was seen to fail with its bug put back. So a passing simulator is not enough by itself: a new rule also needs a direct test.

## Bugs it found

| Bug | What happened | Test |
|---|---|---|
| Every refusal resent the whole window | Traffic grew eight times with each round trip, and the run never ended | `a_rejection_does_not_make_the_leader_send_the_same_batches_again_and_again` |
| Refusals arriving out of order moved the resend point forwards again | A follower that lost its disk never caught up | `after_a_rejection_the_leader_sends_one_batch_at_a_time` |
| The leader remembered "sure" and "holds up to" separately | A follower that restarted unsure was counted, and a message was committed with one sure disk | `a_match_reported_while_unsure_is_not_counted` |

## What the simulator does not show

- **Real disks and files.** The log is a list in memory. [The log's own tests](testing.md#crash-tests-for-the-log) cover the file.
- **The exchange.** No real connections, threads or programs. Joining `raft` to the exchange is separate work with its own chances for mistakes, above all in the list under [what the driver must do](#what-the-driver-must-do).
- **A change of day.** Every log starts at message 1. One test covers a log that starts later.
- **Comparing fingerprints between machines while trading.** The simulator compares them itself.
- **Damage it cannot detect,** such as a file that lost its end exactly between two batches, and two damaged disks. The design promises neither.
- **Load.** Three clients, at most 4 orders in a batch, and a few seconds. No follower is more than some hundreds of batches behind.
- **Trading during faults.** That it resumes is checked only after they stop.
- **Every schedule.** It is a random search. A run that passes shows nothing about the seeds not run.
