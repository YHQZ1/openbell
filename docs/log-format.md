# The log and the ballot

The bytes of a log file, how it is recovered, and the small ballot file beside it. What the log promises to the three copies is in the [stage 3 design](stage-3-unkillable.md#what-the-log-promises). The code is in `crates/sequencer`.

There is one log file for each trading day. Together the files are one log: message numbers carry on from one file to the next. A file is a header, then the opening of the day, then batches, with no gaps. All numbers are big-endian, as in ITCH. A **checksum** is CRC-32 (the IEEE polynomial): a 4-byte number worked out from some bytes, which almost always changes if the bytes do.

## Words

| | |
|---|---|
| **Batch** | The messages saved with one sync. It is saved, read and removed whole |
| **Term** | Which leader's batch this is: 1, 2, 3 and so on. The exchange on one machine always uses 1 |
| **Mark** | A term and a message number. Marks are compared by term first |
| **Opening** | The commands that set up the day. They have times and no message numbers |

## File header, 46 bytes

| Byte | Size | Field |
|---|---|---|
| 0 | 8 | `OBELLLOG` |
| 8 | 2 | Format version, 2 |
| 10 | 4 | Trading day. The log stores the number it is given, such as 20270101 |
| 14 | 4 | Rules version |
| 18 | 8 | Term of the mark just before the first message of this file |
| 26 | 8 | Number of that mark. The first message is one higher |
| 34 | 8 | Length of the opening in bytes, headers included |
| 42 | 4 | Checksum of bytes 0 to 41 |

It is written once and never again. The first file has the mark (0, 0).

## Batch header, 40 bytes

| Byte | Size | Field |
|---|---|---|
| 0 | 4 | `BTCH` |
| 4 | 4 | Length of the body in bytes |
| 8 | 8 | Number of the first message |
| 16 | 4 | Count of messages, at least 1 |
| 20 | 8 | Term |
| 28 | 4 | Link: the header checksum of the batch before it |
| 32 | 4 | Checksum of the body |
| 36 | 4 | Header checksum |

The **header checksum** covers, in this order:

1. the 46 bytes of the file header,
2. the position of the batch in the file, as 8 bytes,
3. bytes 0 to 35 of the batch header.

The first two are not stored again. They are mixed in so that a header is only valid in its own file and at its own position. Message bytes that happen to look like a batch, such as a copy of part of a log, are not mistaken for one.

The **link** of the first header after the file header is the checksum of the whole 46-byte file header. It is there for one case. After a batch is [removed](#removing), a new one is written in its place. Should a disk ever bring back old bytes after the new batch, an old batch could sit at exactly the right position with the right number. Its link names the batch that was removed, so it is not believed.

## The opening

Directly after the file header. It has the same shape as batches, with three differences: its term is 0, the number in each header counts the opening's own entries from 0, and it may take several blocks, each within the batch limits. The file header gives its length, so where it ends is never guessed.

## Body

One entry for each message:

| Size | Field |
|---|---|
| 8 | Time, in nanoseconds since midnight |
| 4 | Length of the message |
| length | The message |

Messages have no stored number. The first has the number in the batch header, and each one after it is one higher. Terms never decrease from one batch to the next. Times never decrease within a file, through the opening and on into the batches. A new file starts again from its opening's times, because they are times of day.

## Limits

| | |
|---|---|
| `MAX_ENTRY`, one message | 64 KiB |
| `MAX_BATCH`, one body, including 12 bytes for each entry | 4 MiB |

Writing refuses anything larger. Reading checks the same limits before it sets memory aside, so a damaged length cannot cause a huge allocation. At most one body is held in memory while reading. For each batch the open log keeps its place, number, term and time, about 50 bytes, so that recent batches and the term of any message are found without reading the file again. The messages themselves are not kept.

## Why this shape

- **One checksum for a whole batch.** A batch is confirmed as a whole, so it is accepted or rejected as a whole.
- **The header has its own checksum.** The length says where the next batch starts. If a damaged length were believed, the search for the next batch would start in the wrong place, and a later good batch could go unseen. Then real damage would look like an unfinished write and be cut.
- **Batches can be found without trusting any length.** When a header is damaged, every later position is tried.
- **The term is under the header checksum.** It decides which of two copies is right.
- **CRC-32 from `crc32fast`.** It catches every change of a single bit and every run of damage up to 32 bits long. Other damage gets through about once in four billion. It protects against accidents, not against someone who can edit the file. The crate is small, widely used, has one dependency of its own and passes `cargo deny`.

## Recovery

Opening a file first checks the opening. **Any fault in it refuses the file:** it was written before the file had its name, so it can never be an unfinished write.

Then it reads every batch from the start. At the first one that is not right:

| What is there | Result |
|---|---|
| Fewer than 40 bytes | Cut |
| A damaged header or a wrong link, and no intact header of a later batch anywhere after it | Cut |
| A damaged header or a wrong link, and an intact header of a later batch after it | Refuse |
| A damaged header or a wrong link, with more bytes left than the largest batch takes up | Refuse |
| An intact header, and the file ends before the body does | Cut |
| An intact header, a body that fails its checksum, and the file ends there | Cut |
| An intact header, a body that fails its checksum, and more bytes after it | Refuse |
| An intact header that this code could not have written: wrong message number, no messages, term 0 or lower than the one before, over a limit, entries that do not fill the body, or a time that goes backwards | Refuse |

A **later batch** is one whose first message number is higher than the number expected at the damaged place. Its header is enough, even if its body is damaged: a batch is only written after the one before it was confirmed.

A refusal names the byte where the damage starts and the first message number of that batch, and changes nothing. The wrong trading day or rules version, and a file that is not a log, are refused in the same way.

Then, before anything is replayed or added:

1. If anything is to be cut, **the caller is told first**, with the number of bytes. It can save something, such as "unsure" in the ballot, before the evidence is gone. If that fails, nothing is cut.
2. The file is truncated to the end of the last good batch, even if it already looks that long. An earlier truncate may not have reached the disk.
3. The last good batch is written again, unchanged.
4. The file and its folder are synced.

Steps 3 and 4 matter because what can be read is not always on the disk. A program can be killed between writing and syncing. A sync can fail, and Linux then treats the unwritten data as saved: a second sync succeeds without writing it. Only the last batch can be in that state, and writing it again marks it for writing.

## Writing

A batch is one write followed by one sync. A leader **appends**: the log gives the numbers, raises any time that is earlier than the one before it, and returns both. A follower **saves** a batch as the leader made it, and it is refused if its first number is not the next one, its term is lower than the last one, or a time goes backwards. Term 0 is never written.

Both return only after the sync succeeds. If the write or the sync fails, the log refuses every later write and removal. The sync is not retried.

## Removing

A follower may hold batches that were never committed and that the new leader does not have. `remove_from` takes away everything from a message number on. The number must be the first of a batch in this file. It truncates the file at that batch and **syncs before returning**, so nothing is ever written where the old bytes might still be. A failure makes the log unusable.

Only the newest file is ever cut this way. A new file is begun only when the message that ends the day is committed, so everything in an older file is committed.

| A crash | What the next start finds |
|---|---|
| Before the truncate reaches the disk | The log as it was. The removal did not happen, and nobody was told it had |
| After the sync | The shorter log |
| While writing the replacement | The shorter log, with the torn replacement cut |

## Creating a file

1. Write the header and the whole opening to `<name>.new`, with that file locked.
2. Sync it.
3. Rename it to `<name>`.
4. Sync the folder, so that the new name survives a power failure.

So `<name>` is either missing or has a complete header and opening. The exchange uses this for a [new trading day](code-guide.md#a-new-trading-day), which must be there whole or not at all. A leftover `<name>.new` is from a creation that did not finish, and the next creation overwrites it. Creating never replaces an existing log. The folder must already exist.

## Version 1

Version 1 had a 22-byte file header without a mark or an opening, and 28-byte batch headers without a term or a link. The bodies are the same. Opening a version 1 file turns it into version 2:

1. The old file is read and checked by the rules above. Damage refuses it, untouched. An unfinished end is reported to the caller as a cut.
2. A copy of every byte of it, the unfinished end too, is written to `<name>.v1` and synced, and the folder synced. It needs no temporary name: until step 4 the same bytes are still under `<name>`.
3. The version 2 file is written to `<name>.new` and synced. Every batch keeps its messages, numbers and times and gets term 1. There is no opening: the commands that were one stay numbered messages, so that every number, reply and stream position is the same as before.
4. It is renamed over `<name>`, and the folder synced.

The old file is never written to. Until the rename in step 4, `<name>` is the untouched version 1 file and the next start does it all again. After it, `<name>` is complete. The original is kept for as long as you like. A `<name>.v1` that is already there is replaced.

Only the newest file is opened, so older days stay in version 1. A program from before version 2 refuses a version 2 file as an unknown format. To go back to it, put `<name>.v1` back under `<name>`, and lose what was traded since.

## The ballot, 24 bytes

What a machine must remember besides its log. [Three machines](replication.md) write it, as `ballot` in the log folder.

| Byte | Size | Field |
|---|---|---|
| 0 | 8 | `OBELVOTE` |
| 8 | 2 | Format version, 1 |
| 10 | 8 | Term |
| 18 | 1 | Vote in that term: 0 none, 1 machine A, 2 B, 3 C |
| 19 | 1 | 1 if this machine is unsure, else 0 |
| 20 | 4 | Checksum of bytes 0 to 19 |

It is replaced in one step: written to `<name>.new`, synced, renamed, and the folder synced. Loading says **missing**, **damaged** or gives the ballot. Anything but exactly this shape is damaged. An intact ballot of another format version is an error.

Loading a good ballot writes it again before returning it. What could be read might not be on the disk, for example after a failed folder sync, and a machine must not act on a vote it could forget. Saving refuses a term lower than the saved one, and a different vote within the same term. A missing or damaged ballot may be replaced by any other.

## One program at a time

The open file holds an exclusive `flock` lock. A second attempt is refused, and the lock goes away with the process, however it ends. The lock is advisory: it stops only programs that ask for it. Network file systems are not supported.

## What the checks cannot see

- **Damage to the last batch.** A confirmed last batch that the disk later damages looks like an unfinished one and is cut. This is the limit the design names. Replication in stage 3 covers it.
- **Damage to a batch and to every later header.** With no intact later header, and no more bytes than one batch could take, several damaged batches look like one unfinished batch and are all cut.
- **A file that lost its end exactly between two batches.** What is left looks complete. Nothing outside the file records how long it should be.
- **Damage that keeps the checksum,** about one in four billion for random damage.
- **A disk that says it has saved data and has not.**
- **A removed batch that comes back by itself.** If a disk restored exactly the bytes that were cut off, with nothing written over them, the log would again be as it was before the removal. That is a state the machine has been in, and a leader removes it again.

Two more limits follow from how opening works:

- **Writing the last batch again touches confirmed data.** The bytes are the same, so an interrupted write normally leaves them as they were. A drive that destroys old data when a write is interrupted could damage that batch.
- **A failed folder sync** while a log is created or upgraded. The next open syncs the folder again, which helps only if the system still means to write the name. If it does not, a power failure can lose the whole file, or bring back the version 1 file without what was traded since. After a disk error during either, copy the file, delete it and put the copy back.

## What syncing does

Read from the standard library source of Rust 1.101.0 (`library/std/src/fs.rs`, `sys/fs/unix.rs` and `sys/pal/unix/mod.rs`) on GitHub, because the installed toolchain does not include it.

| Call | Linux | macOS |
|---|---|---|
| `File::sync_data`, used for the files | `fdatasync` | `fcntl(F_FULLFSYNC)` |
| `File::sync_all`, used for the folder | `fsync` | `fcntl(F_FULLFSYNC)` |

- **Linux.** `fdatasync` saves the data, and the metadata needed to read it back, such as a new length. It does not save times such as the last change.
- **macOS.** Plain `fsync` on macOS leaves data in the drive's own cache. `F_FULLFSYNC` also asks the drive to empty it, which is why it is slow. Both calls do this, so on a Mac there is no cheaper choice between them. There is no fallback: on a file system that does not support it, the sync fails and the log becomes unusable.
- **Interrupted calls.** Both methods repeat the call if it returns `EINTR`, which means a signal interrupted it. Every other error is returned.

The folder sync is needed because a file's name is stored in the folder, not in the file.
