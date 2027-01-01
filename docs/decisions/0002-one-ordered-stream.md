# 2. One ordered stream at the centre

**Status:** accepted, January 2027

## Situation

The first version split one trade across several services, each with its own database. Messages could be lost between them or applied twice, which caused most of the [bugs we found](../lessons-from-v1.md).

## Choice

A sequencer numbers every message. All other components read that one stream and hold no other source of truth. The matching engine is single-threaded and deterministic, so the same stream always gives the same state.

Standby engines, crash recovery, replay and debugging then all work the same way: read the stream again.

## What we give up

- The sequencer limits total throughput, and everything depends on it. Replication in stage 3 covers its failure.
- One engine uses one core. Splitting symbols between engines comes in stage 4.
- Engine code must never read the clock, use randomness or depend on hash-map order.

## What would change our mind

Measurements showing the sequencer cannot keep up even after stage 4 tuning.
