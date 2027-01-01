# Progress

Last updated: 1 January 2027

**Now:** stage 1 of 5, [replay a real Nasdaq day](stage-1-replay.md).

**Next:** the order book in `crates/book`. The [design](stage-1-replay.md#order-book-design-first-version) is written and waiting for the owner to approve it.

## Stage 1

- [x] Workspace, quality checks and CI, passing on Linux
- [x] ITCH 5.0 parser
- [x] Replay tool that counts messages and reports bad ones
- [ ] Order book
- [ ] State hash and priority check
- [ ] Parser fuzzing
- [ ] WebSocket service and live view
- [ ] Full-day run, benchmarks and write-up

## Open questions

| Question | Needed by |
|---|---|
| What do the terms of Nasdaq's sample data allow? | Before publishing any demo or recording that shows it |
| Use a Raft library or write our own? | Stage 3 |
| How to run multicast in the cloud, which mostly does not support it? | Stage 4 |

## Waiting on

- A full trading day of data, about 3.5 GB. See [data/README.md](../data/README.md).

## Log

**1 January 2027.** Started Openbell to replace ESX. Built the parser and replay tool. On the first 386,783 messages of 30 July 2019, every message decoded and the counts matched a separate Python decoder. That slice ends at 04:07, before normal trading, and contains no `C` messages, so those are covered only by hand-built tests.
