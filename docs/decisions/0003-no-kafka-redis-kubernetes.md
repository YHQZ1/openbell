# 3. No Kafka, Redis or Kubernetes

**Status:** accepted, January 2027

## Situation

The first version used Kafka and Redis and planned for Kubernetes. Each has to earn its place here.

## Choice

| Tool | Why not |
|---|---|
| **Kafka** | Our own log already gives order and replay, and building it is the point of the project |
| **Redis** | The engine keeps its state in its own memory. A cached balance went stale in the first version |
| **Kubernetes** | We need direct control of CPU cores and networking, which it makes harder |

Postgres stays for accounts and the ledger, and ClickHouse is planned for history. Both read from the stream and never sit on the order path.

## What we give up

- We write and test the storage and replication code ourselves.
- We script deployment ourselves.

## What would change our mind

Kafka could be added later to feed outside consumers, as long as the order path never depends on it.
