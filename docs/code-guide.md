# Code guide

The code has no comments, so this guide explains how to read it. Start with `frame.rs`, then `itch.rs`, then `main.rs`.

## How the pieces connect

A **crate** is one unit of Rust code. A library crate has `lib.rs` and is used by other code. A binary crate has `main.rs` and can be run. The root `Cargo.toml` joins them into one **workspace**.

```
bins/replay/src/main.rs       opens the file, loops, prints the report
        | uses
crates/protocol/src/
        frame.rs              cuts the file into messages
        itch.rs               turns each message into a Rust type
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

## main.rs: the replay tool

The input passes through layers, each wrapping the one before: file, buffer, decompressor, buffer, `FrameReader`.

It counts bad messages and carries on, then exits with an error at the end. One bad message should not hide the rest of the report.

## The tests

| File | What it checks |
|---|---|
| `frame.rs`, at the bottom | Clean endings and cut-off files |
| `crates/protocol/tests/itch.rs` | Each decoded type against bytes built from the spec, plus random input |
| `bins/replay/tests/replay.rs` | The real program, run on small files it creates |

`proptest!` runs a test many times with random input. If one fails, it searches for the smallest input that still fails and prints that.
