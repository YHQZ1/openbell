# 5. The log stores inputs, not results

**Status:** accepted, January 2027

## Situation

After a crash, the exchange must get back to exactly where it was. The log could store every request that came in, or every trade and balance change that came out.

## Choice

Store only what came in. The engine gives the same results for the same input, so results are worked out again by replaying. Setup, such as new accounts and deposits, goes in the log too, because it also affects the engine.

There is then one truth, and no second record that could disagree with it. In stage 3, standby engines read the same log.

## What we give up

- Recovery has to run the whole day again. Saved snapshots can shorten that later.
- A log only makes sense with the matching rules it was written under. Each file names its rules version, and the engine refuses any other.
- Any hidden randomness in the engine breaks recovery, so the tests compare fingerprints at every message.

## What would change our mind

Replaying a full day taking too long even with snapshots.
