# Stage 4: fast and big

**Status:** design of 2 January 2027. The owner approved stages 4 and 5 in advance, with one limit: spend no money. They had not read this page when building began. [The choices](#the-choices) are listed so they can be changed later.

Stage 3 made the exchange safe and slower. This stage wins speed back, makes it able to run for hours, and lets anyone repeat the figures on Linux.

**The rule for this stage:** measure, change one thing, measure again. A change stays only if it clearly helps and every test still passes. Nothing that makes the exchange less safe goes in, however fast it is.

## Where we start

All on [one laptop](benchmarks.md#the-exchange-under-load), new orders only, 5 seconds a run.

| | One machine | Three machines |
|---|---|---|
| Orders a second it keeps up with | 300,000 | about 125,000 |
| Time to confirm an order at 100,000 a second, median | 2.4 ms | about 20 ms |
| Leader killed, until trading resumes | | 0.5 s median, 1.5 s at most |
| Leader frozen, until its clients move | | about 3 s |
| Memory | Grows all day: 531 MB partway through 8 seconds at the highest load tried | The same |

## The pieces, in order

### 1. Bigger batches

Orders are saved in batches, because one sync to disk costs about the same for one order as for a thousand. A batch holds at most 1,000 today, and the next waits for the disk.

- **One machine:** 1,000 orders for each sync of about 2.6 ms allows at most 385,000 a second. We measured 300,000.
- **Three machines:** the leader has at most two unsaved batches. Three copies sharing one disk take longer to save each, so the same limit bites earlier.

This explanation fits the figures and has not been tested. The experiment is to raise the limit and see whether the ceiling moves. A batch still never waits to fill up, so a lone order is not delayed.

**The risk** is a longer wait for whoever is in a large batch, and a larger message between the machines. So the delay for 99 in 100 orders is measured with the rate, and the largest batch must still fit in [one frame](replication.md).

### 2. Finding orders faster

The book finds an order by its number in a hash map. The standard hasher resists input chosen to make it slow. [An experiment](benchmarks.md#a-faster-hasher-for-finding-orders) with two faster ones made book updates about 20% faster.

`foldhash` keeps a random seed for each map, so nobody can prepare bad numbers in advance. On our own exchange the engine also hands out the order numbers, so a client cannot choose them. The map is only used to look things up and never to go through them in order, so the seed cannot change a result. It goes in if the gain shows in the whole exchange or the replay tool, and not only in a small benchmark.

### 3. A day that fits in memory

The exchange keeps every reply and feed message of the day in memory, so that a program that reconnects can ask for anything it missed. At a high load that fills the machine in minutes.

**The change:** each stream keeps its latest few megabytes in memory and moves older messages to a file. A reader that is up to date never touches the file. One that is far behind reads from it, without holding up the engine.

- **The file is scratch.** The [log](log-format.md) stays the only record. The file is never synced, is thrown away at every start and is rebuilt by replaying the log, as the memory is today.
- **The list of where each message ends** grows too, so it keeps one entry for each block instead of one for each message.
- If the file cannot be written, the exchange stops with a clear message. Dropping old messages quietly would leave a client with a hole.

### 4. A frozen leader

A leader that is killed closes its connections, so its clients move at once. A frozen one says nothing, and clients wait 3 seconds before they try another. That missed stage 3's goal of 2 seconds.

The exchange says something at least once a second. Saying it more often allows a shorter wait. The new wait must still be several of those signs long, so that one late sign on a busy machine does not send everybody away from a healthy leader.

### 5. Hours of load

So far the longest heavy run is seconds on one log, or an hour spread over many. A run of at least two hours on one cluster will record the delay, memory, file sizes and threads through time. Flat lines are the goal. At the end, the three copies must agree, money must balance and a restart must give the same state.

### 6. Linux

A workflow that is started by hand builds the exchange on GitHub's free Linux machines, runs the load test and publishes a table.

**What that number is worth:** those machines are virtual, shared and small, and their disks are not ours to know. It shows that the exchange works on Linux, and lets anyone repeat the run. It does not show how fast a real server would be, and the page will say so next to the figures. Anyone with a real Linux machine can run the same command.

## The choices

| Choice | Chosen | Why | How hard to change later |
|---|---|---|---|
| Rent a server for clean figures? | No | No money is to be spent | Easy: run the same command there |
| Sync less often to go faster? | No | A confirmed order could be lost in a power failure | |
| Where do old replies go? | A scratch file beside the log | Simple, and the log already holds everything needed to rebuild it | Easy: one module |
| Which hasher? | `foldhash`, if it helps | Nearly as fast as the fastest tried, and keeps a random seed | Easy: one line |
| One engine thread for each stock? | No | One order of events for everything is what makes copies identical and replay exact. The disk is the limit, not the engine | Hard |
| Send the feed by multicast, as real exchanges do? | No | It needs a network of our own, and most cloud networks do not support it | Medium |
| Skip the operating system's network code, as the fastest exchanges do? | No | It needs special network cards | Hard |

## Done when

- [x] One machine keeps up with more than 300,000 orders a second in all three passes, or the page shows what stops it. With 2 clients it kept up with 500,000. With 8 it kept up with 300,000 every time and 400,000 once in three, and [what limits it now](benchmarks.md#what-limits-it-now) is matching, then the disk.
- [x] Three machines keep up with more than 125,000 a second in all three passes, or the page shows what stops it. They kept up with [150,000 from 8 clients and 200,000 from 2](benchmarks.md#before-and-after).
- [x] At 100,000 orders a second, 99 in 100 are confirmed no later than before.
- [ ] Memory stops growing with the number of orders sent, shown by a run of at least two hours.
- [ ] After that run the copies agree, money balances, and a restart gives the same state.
- [ ] Clients of a frozen leader are trading again within 2 seconds.
- [ ] The kill tests of stage 3 pass again on the final code.
- [ ] Anyone can start the Linux run, and its figures are published with what they do not show.
