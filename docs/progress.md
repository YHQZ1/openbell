# Progress

Last updated: 2 January 2027

**Now:** stage 4 of 5, [fast and big](stage-4-fast-and-big.md). Stages 1, 2 and 3 are finished.

**Next:** finding orders faster.

## Stage 1

- [x] Workspace, quality checks and CI, passing on Linux
- [x] ITCH 5.0 parser
- [x] Replay tool that counts messages and reports bad ones
- [x] Order book, tested against a slow version
- [x] Replay tool rebuilds every stock's book, with a state hash and priority check
- [x] Parser fuzzing
- [x] Terminal screen on simulated data
- [x] WebSocket service, and the terminal connected to it
- [x] Benchmarks for the order book and the replay path
- [x] Coverage reports for Rust and the terminal
- [x] [Full-day run](stage-1-replay.md#the-full-day) and write-up

## Stage 2

- [x] Design, approved by the owner
- [x] OUCH, SoupBinTCP and writing ITCH
- [x] Matching engine
- [x] Log
- [x] One program, with restart and crash tests
- [x] Bots and the first load test
- [x] Our own feed in the terminal
- [x] Login and trading for people

## Stage 3

- [x] Design, approved by the owner
- [x] [Raft rules and the crash simulator](raft.md)
- [x] [Log file, version 2](log-format.md), and the ballot
- [x] [Three programs that replicate one exchange](replication.md)
- [x] [Clients that find the leader](replication.md#how-a-client-finds-the-leader)
- [x] [Killing real leaders under load](benchmarks.md#killing-leaders-under-load)
- [x] [The page that shows the three machines](pages.md)

## Stage 4

- [x] Design, approved by the owner in advance
- [x] Bigger batches: [three machines keep up with 150,000 to 200,000 orders a second](benchmarks.md#bigger-batches)
- [ ] Finding orders faster
- [ ] A day that fits in memory
- [ ] A frozen leader
- [ ] Hours of load
- [ ] Linux

## Open questions

| Question | Needed by |
|---|---|
| What do the terms of Nasdaq's sample data allow? | Before publishing any demo or recording that shows it |

## Log

**1 January 2027.** Started Openbell to replace ESX. Built the parser and replay tool. On the first 386,783 messages of 30 July 2019, every message decoded and the counts matched a separate Python decoder. That slice ends at 04:07, before normal trading, and contains no `C` messages, so those are covered only by hand-built tests.

**1 January 2027.** The owner approved the order book design and it was built in `crates/book`. The replay tool does not use it yet. As a one-off check, a throwaway program ran the slice through it: all 149,601 book changes were accepted, no bid was ever above an ask, and the 9,997 orders left at the end matched a separate Python version, including their order in line. That program was not kept, so the check becomes repeatable only when the replay tool uses the book.

**1 January 2027.** Added fuzzing for the parser and the frame reader. In a 60-second run they handled 72 million and 9 million inputs with no crash, and the fuzzers caught every bug planted to test them.

**1 January 2027.** The replay tool now rebuilds every stock's book. On the 30 July 2019 slice it made 149,601 book changes and refused none. All 186 executions hit the first order in line, no book was locked or crossed, and the state hash was `a1b139e64e762e7a`. Two separate Python versions gave the same hash, one of them written only from the documented format. The slice ends at 04:07, so normal trading is still unchecked.

**1 January 2027.** Built the terminal screen in `web/`, on simulated data. Review planted 12 bugs and five got past its tests. One showed a check that could never fire, which was removed. The tests now catch the other four. Not yet tried in Safari, in Firefox, on a real phone or with a screen reader.

**1 January 2027.** Added [benchmarks](benchmarks.md) for the order book and the replay path. A second run during review gave nearly the same figures. On the real slice, decompression takes longer than everything else put together. Keeping the stocks in a list instead of a tree made the slice about 9% faster in an experiment, and is not in the code yet.

**1 January 2027.** The terminal now plays a recorded file through `bins/marketdata`. On the 30 July 2019 slice, the trades, volume and final book of the four most traded stocks matched a separate Python version exactly. Review planted 23 bugs and five got past the tests. One was a check that did nothing, now removed, and new tests catch the other four. The slice ends at 04:07, so a busy market has not been tried.

**1 January 2027.** Added [coverage reports](testing.md#coverage). The first one showed that no test pressed a key, clicked a button or drew a chart in the terminal. New tests do, which took its line coverage from 69% to 92%, and they caught all 12 bugs planted to test them.

**1 January 2027.** `crates/protocol` now reads and writes OUCH 5.0 and SoupBinTCP 3.00, and writes ITCH. Review checked the reply layouts against the spec and planted 19 bugs, all caught. Nothing outside this project has talked to it yet, so a misreading of the spec that the tests share would not show.

**1 January 2027.** Built the matching engine in `crates/engine`. It agreed with a slow, separately written version over 40,000 random days, and review planted 24 bugs, all caught. No program uses it yet, and its fingerprint has been checked for the same value on the Mac and in CI on Linux.

**1 January 2027.** Built the log in `crates/sequencer`, with its bytes described in [log-format](log-format.md). Random crash sequences on a pretend disk and killing a real process at random moments lost no confirmed message. Review planted 21 bugs: one survived and now has a test. Real power failures have not been tested, and no program uses the log yet.

**1 January 2027.** Built `bins/exchange`, which joins the order messages, log and engine into one program. Killing it 1,500 times under load lost no confirmed order, and every restart gave the same state, replies and feed. That was a kill of the process, not a power failure. Review planted 23 bugs, all caught, and traded against it with a separate Python client written from the public specs, which found no disagreement. Market close is not built, and the replies and feed are kept in memory all day.

**1 January 2027.** Built `bins/bots`: three market makers and four takers that trade five invented stocks over OUCH, and a [load test](benchmarks.md#the-exchange-under-load). In a 30-minute run no order was rejected and no book lost a side. On one laptop the exchange kept up with 300,000 new orders a second from 8 clients, and the disk is what stops it going faster. In review the bots recovered from three hard kills of the exchange in 42 seconds. Review also found that `openbell-load --folder` deleted the whole folder it was given, which is fixed and has a test. Review planted 24 bugs and five got past the tests. One was a duplicated line, now removed. Two have new tests. The other two weaken checks that only matter if the engine is wrong, and breaking the engine on purpose showed those checks work.

**1 January 2027.** The terminal shows our own exchange live. `bins/marketdata` follows the exchange's feed and serves up to 1,024 viewers, and the feed client now lives in `crates/client`, shared with the bots. In a real browser the order book on screen matched a separate Python rebuild from the feed exactly, including after the exchange was killed and restarted. The layout was checked in Chrome at desktop and phone widths, not in Safari, in Firefox or on a real phone. Review planted 30 bugs and one got past the tests, a changed error message, which now has a test.

**1 January 2027.** Replayed the [full day](stage-1-replay.md#the-full-day) of 30 December 2019: 268,744,780 messages, all parsed and none refused. A separate C++ version had the same state hash at every hour. The run found a mistake in the book: orders at one price must queue by order number, not by when the feed announced them. Fixed, with a test. The replay tool now prints the hash every hour and sorts the exceptions into groups. Review planted 15 bugs and one got past the tests, a wrong total in the printed report, which now has a test.

**2 January 2027.** Published [v0.1.0](https://github.com/YHQZ1/openbell/releases/tag/v0.1.0), the end of stage 1.

**2 January 2027.** Built `bins/web`, the [web service](web-service.md) that logs people in and trades for them. It has no pages yet, and has met only a pretend GitHub and a pretend exchange. Its author planted 48 bugs. Review planted 24 more and nine got past the tests: one showed a line that was not needed, now removed, and new tests catch the other eight.

**2 January 2027.** The exchange changes day by itself at midnight UTC, and people keep their money and shares. Its [private door](stage-2-people.md#how-the-two-programs-talk) lets the web service open accounts, trade for people and hand over bot keys. The web service and the exchange now run together in tests: kills, a bot with its own key, and a midnight. GitHub is still a pretend one. Review planted bugs in this part too: three got past the tests, and new tests now cover all three.

**2 January 2027.** Built the [pages for people](pages.md) in the look the owner chose: dark only, with a logo of two interlocking lines. In headless Chrome, against the real exchange, bots and web service and a pretend GitHub, a person logged in, bought, sold, placed and cancelled orders, and traded through a bot with a key. With an order on its way, the exchange and the web service were each killed, and each order was carried out once. Across a real midnight the page kept the same cash and shares and dropped the waiting order. Review found the portfolio laid out wrongly on a wide screen, which no test could see; a test now guards the cause. Of 64 planted bugs, 17 got past the tests at first. One changed nothing and one showed a check that was not needed, which was removed. The other 15 are now caught. Not yet tried: a real GitHub login, Safari, Firefox, a real phone or a screen reader.

**2 January 2027.** The owner logged in with the real GitHub. A test that failed once on GitHub led to a real bug: a viewer could be left with an empty book after midnight. The market data service looked for the chosen stock once, and if it looked before the new day's list arrived it never looked again. It happened in 2 of 48 midnights on a busy Mac. It now keeps looking, and two tests that failed before the fix cover it.

**2 January 2027.** Stage 2 is finished. The owner bought 200 shares in the browser, in two fills, and the portfolio was right to the cent. Every bug from version one that belongs to stage 2 now has a [named test](lessons-from-v1.md). One was missing: an order whose cost wraps around to zero in 32 bits.

**2 January 2027.** Published [v0.2.0](https://github.com/YHQZ1/openbell/releases/tag/v0.2.0), the end of stage 2. The owner approved the [design for stage 3](stage-3-unkillable.md) with all four choices as recommended.

**2 January 2027.** Built the [Raft rules and the crash simulator](raft.md). A million simulated runs pass on the worker's final code, and every well-known mistake planted in it is caught. It found three gaps in the design, now closed. Review planted 24 more bugs. 15 got past the tests and 150,000 runs each: 14 now have direct tests, and one showed a line that was not needed. Nothing uses the rules yet.

**2 January 2027.** Built [version 2 of the log](log-format.md) and the ballot, and moved the exchange onto it. A version 1 log is upgraded when it is first opened, and the original is kept beside it. The worker's long runs passed: 200,000 random cases and 600 kills of the log, and 2,100 kills of the exchange. Nothing runs on three machines yet.

**2 January 2027.** The exchange runs as [three programs that replicate one log](replication.md). With light trading the leader was killed 400 times: another took over in about 0.4 seconds, 1 second at most, and no confirmed order was lost or repeated.

**2 January 2027.** The bots, the web service and the market data service [find the new leader](replication.md#how-a-client-finds-the-leader) by themselves. Review planted 34 bugs and six got past the tests, which now catch them. A frozen leader takes clients about 3 seconds to leave, which misses the 2 second goal set for a killed one.

**2 January 2027.** [Killed the leader 1,000 times](benchmarks.md#killing-leaders-under-load) at 100,000 orders a second, and followers 332 times. No confirmed order was lost or repeated, and trading resumed in 0.5 seconds (median) and 1.5 at most. The run also led to a fix that lets a machine that is far behind catch up under load. Review planted 13 bugs: six got past the tests and are now caught. All three programs shared one Mac and one disk.

**2 January 2027.** Built the page that [shows the three machines](pages.md), which finishes stage 3. In a browser, with a pretend GitHub, a person bought shares, the leader was frozen and the next one killed, and trading resumed each time with the same cash and shares in the portfolio. Review found that restarting all three machines could be reported as a takeover, which is fixed and has a test. Not tried: Safari, Firefox, a real phone or a screen reader. The owner approved the designs for stages 4 and 5 in advance, and will read them afterwards.

**2 January 2027.** Published [v0.3.0](https://github.com/YHQZ1/openbell/releases/tag/v0.3.0), the end of stage 3. Wrote the [design for stage 4](stage-4-fast-and-big.md). Raised the batch limit and the queue in front of it from about 1,000 to 4,000, [measured before and after](benchmarks.md#bigger-batches).
