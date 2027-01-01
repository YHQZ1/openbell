# The log file

The bytes of a log file and how it is recovered. What the log is for is in the [stage 2 design](stage-2-exchange.md#the-log). The code is in `crates/sequencer`.

A log is one file: a header, then batches, one after another, with no gaps. All numbers are big-endian, as in ITCH. A **checksum** is CRC-32 (the IEEE polynomial): a 4-byte number worked out from some bytes, which almost always changes if the bytes do.

## File header, 22 bytes

| Byte | Size | Field |
|---|---|---|
| 0 | 8 | `OBELLLOG` |
| 8 | 2 | Format version, 1 |
| 10 | 4 | Trading day. The log stores the number it is given, such as 20270101 |
| 14 | 4 | Rules version |
| 18 | 4 | Checksum of bytes 0 to 17 |

It is written once and never again.

## Batch header, 28 bytes

| Byte | Size | Field |
|---|---|---|
| 0 | 4 | `BTCH` |
| 4 | 4 | Length of the body in bytes |
| 8 | 8 | Number of the first message |
| 16 | 4 | Count of messages, at least 1 |
| 20 | 4 | Checksum of the body |
| 24 | 4 | Header checksum |

The **header checksum** covers, in this order:

1. the 22 bytes of the file header,
2. the position of the batch in the file, as 8 bytes,
3. bytes 0 to 23 of the batch header.

The first two are not stored again. They are mixed in so that a header is only valid in its own file and at its own position. Message bytes that happen to look like a batch, such as a copy of part of a log, are not mistaken for one.

## Body

One entry for each message:

| Size | Field |
|---|---|
| 8 | Time, in nanoseconds since midnight |
| 4 | Length of the message |
| length | The message |

Messages have no stored number. The first has the number in the batch header, and each one after it is one higher. Numbers start at 1. Times never decrease, also from one batch to the next.

## Limits

| | |
|---|---|
| `MAX_ENTRY`, one message | 64 KiB |
| `MAX_BATCH`, one body, including 12 bytes for each entry | 4 MiB |

Writing refuses anything larger. Reading checks the same limits before it sets memory aside, so a damaged length cannot cause a huge allocation. At most one body is held in memory while reading.

## Why this shape

- **One checksum for a whole batch.** A batch is confirmed as a whole, so it is accepted or rejected as a whole.
- **The header has its own checksum.** The length says where the next batch starts. If a damaged length were believed, the search for the next batch would start in the wrong place, and a later good batch could go unseen. Then real damage would look like an unfinished write and be cut.
- **Batches can be found without trusting any length.** When a header is damaged, every later position is tried.
- **CRC-32 from `crc32fast`.** It catches every change of a single bit and every run of damage up to 32 bits long. Other damage gets through about once in four billion. It protects against accidents, not against someone who can edit the file. The crate is small, widely used, has one dependency of its own and passes `cargo deny`.

## Recovery

Opening reads every batch from the start. At the first one that is not right:

| What is there | Result |
|---|---|
| Fewer than 28 bytes | Cut |
| A damaged header, and no intact header of a later batch anywhere after it | Cut |
| A damaged header, and an intact header of a later batch after it | Refuse |
| A damaged header, with more bytes left than the largest batch takes up | Refuse |
| An intact header, and the file ends before the body does | Cut |
| An intact header, a body that fails its checksum, and the file ends there | Cut |
| An intact header, a body that fails its checksum, and more bytes after it | Refuse |
| An intact header that this code could not have written: wrong message number, no messages, over a limit, entries that do not fill the body, or a time that goes backwards | Refuse |

A **later batch** is one whose first message number is higher than the number expected at the damaged place. Its header is enough, even if its body is damaged: a batch is only written after the one before it was confirmed.

A refusal names the byte where the damage starts and the first message number of that batch, and changes nothing. The wrong trading day or rules version, and a file that is not a log, are refused in the same way.

Then, before anything is replayed or added:

1. The file is truncated to the end of the last good batch, even if it already looks that long. An earlier truncate may not have reached the disk.
2. The last good batch is written again, unchanged.
3. The file and its folder are synced.

Steps 2 and 3 matter because what can be read is not always on the disk. A program can be killed between writing and syncing. A sync can fail, and Linux then treats the unwritten data as saved: a second sync succeeds without writing it. Only the last batch can be in that state, and writing it again marks it for writing.

## Writing

A batch is one write followed by one sync. `append` returns only after the sync succeeds. If the write or the sync fails, the log refuses every later `append`. The sync is not retried.

## Creating a file

1. Write the header to `<name>.new`, with that file locked.
2. Sync it.
3. Write the first entries, if the caller gives any, as ordinary batches. More than `MAX_BATCH` takes several.
4. Rename it to `<name>`.
5. Sync the folder, so that the new name survives a power failure.

So `<name>` is either missing or has a complete header and all its first entries. The exchange uses this for the opening of a [new trading day](code-guide.md#a-new-trading-day), which must be there whole or not at all. A leftover `<name>.new` is from a creation that did not finish, and the next creation overwrites it. Creating never replaces an existing log. The folder must already exist.

## One program at a time

The open file holds an exclusive `flock` lock. A second attempt is refused, and the lock goes away with the process, however it ends. The lock is advisory: it stops only programs that ask for it. Network file systems are not supported.

## What the checks cannot see

- **Damage to the last batch.** A confirmed last batch that the disk later damages looks like an unfinished one and is cut. This is the limit the design names. Replication in stage 3 covers it.
- **Damage to a batch and to every later header.** With no intact later header, and no more bytes than one batch could take, several damaged batches look like one unfinished batch and are all cut.
- **A file that lost its end exactly between two batches.** What is left looks complete. Nothing outside the file records how long it should be.
- **Damage that keeps the checksum,** about one in four billion for random damage.
- **A disk that says it has saved data and has not.**

Two more limits follow from how opening works:

- **Writing the last batch again touches confirmed data.** The bytes are the same, so an interrupted write normally leaves them as they were. A drive that destroys old data when a write is interrupted could damage that batch.
- **A failed folder sync** while a log is created. The next open syncs the folder again, which helps only if the system still means to write the name. If it does not, a power failure can lose the whole file. After a disk error during creation, delete the file and create it again.

## What syncing does

Read from the standard library source of Rust 1.101.0 (`library/std/src/fs.rs`, `sys/fs/unix.rs` and `sys/pal/unix/mod.rs`) on GitHub, because the installed toolchain does not include it.

| Call | Linux | macOS |
|---|---|---|
| `File::sync_data`, used for the log file | `fdatasync` | `fcntl(F_FULLFSYNC)` |
| `File::sync_all`, used for the folder | `fsync` | `fcntl(F_FULLFSYNC)` |

- **Linux.** `fdatasync` saves the data, and the metadata needed to read it back, such as a new length. It does not save times such as the last change.
- **macOS.** Plain `fsync` on macOS leaves data in the drive's own cache. `F_FULLFSYNC` also asks the drive to empty it, which is why it is slow. Both calls do this, so on a Mac there is no cheaper choice between them. There is no fallback: on a file system that does not support it, the sync fails and the log becomes unusable.
- **Interrupted calls.** Both methods repeat the call if it returns `EINTR`, which means a signal interrupted it. Every other error is returned.

The folder sync is needed because a file's name is stored in the folder, not in the file.
