# 4. Raft inside the log, not etcd

**Status:** accepted, January 2027. Built in stage 3.

## Situation

When the lead sequencer dies, another must take over without losing acknowledged messages. The first plan was to use etcd, a separate system, to pick the leader.

## Choice

Put leader election inside the replicated log, using the Raft algorithm. A replica can lead only if it holds every acknowledged message.

With etcd, one system decides who leads and another decides what is saved. The two can disagree while a machine is failing, which is exactly when it matters.

## What we give up

- Raft is hard to get right. The crash simulator in `crates/sim` has to exist first.

## Our own, not a library

Decided on 2 January 2027: we write our own. The reasons and the risk are in the [stage 3 design](../stage-3-unkillable.md#the-four-choices).

## What would change our mind

The simulator showing problems we cannot fix, or a library that fits well enough to replace our log.
