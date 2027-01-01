# Openbell

A Nasdaq-style stock exchange core in Rust. Read [docs/progress.md](docs/progress.md) first: it says what is done and what is next.

## Rules

- No comments in Rust code. Reasons go in `docs/`.
- No dead code, unused dependencies, empty files or placeholder folders.
- Every change comes with its tests. Every fixed bug gets a test that failed before the fix.
- Run `./scripts/check.sh` before calling work done.
- Commit or push only when asked. Never add `Co-Authored-By` or any other AI attribution to commits or pull requests.
- Market data stays in `data/` and out of git. Tests use bytes built by hand.
- Claim only what a reader can check. Nothing planned is described as working.
- Follow the core rules in [docs/architecture.md](docs/architecture.md): deterministic engine, integer money, checked arithmetic.

## Working with the owner

- They are a backend and infrastructure engineer who knows some Rust and is new to finance.
- Explain in plain words, and explain each finance idea when it first comes up. Add it to [docs/finance.md](docs/finance.md).
- Explain a design before building it, then walk through the code.

## When a piece of work is finished

Update `docs/progress.md`, and `README.md` if what works has changed. Add a file to `docs/decisions/` for any choice that would be costly to reverse. Each fact lives in one file, and other files link to it.

## Commands

```bash
./scripts/check.sh
cargo test -p openbell-protocol
cargo run --release -p openbell-replay -- data/07302019-slice.gz
```

The slice is the first part of a real day and exists only on the owner's machine. It is cut off, so the replay tool exits with an error after printing its counts. Expected: 386,783 messages and no decode failures.
