# Lessons from version one

Openbell replaces ESX, a Go exchange built as eight services. An audit found these bugs. Each one becomes a test here.

| What went wrong | Rule in Openbell | Stage |
|---|---|---|
| A worse price could trade first, because price and time were packed into one number | Price and arrival order are kept separate | 1 |
| Cancelled orders stayed in the book and still traded | Cancel removes the order from the book in the same step | 1, 2 |
| Filled quantity stored the last fill, not the total | Fills add up; remaining plus filled plus cancelled equals the original | 1, 2 |
| `price * quantity` overflowed and skipped the risk check | All money arithmetic is checked | 2 |
| Unfilled market sells rested in the book at price 0 | Market orders never rest | 2 |
| An order that tripped the circuit breaker vanished after being accepted | Every accepted order ends in a reported state | 2 |
| Balances were cached and went stale | The engine owns balances; nothing else caches them | 2 |
| Better-price fills left cash locked | Unused collateral is released on every fill | 2 |
| Trades could vanish in a crash before being published | Nothing is acknowledged before it is saved | 2, 3 |
| A redelivered message moved money twice | Every consumer tracks the last number it applied | 2, 5 |
| Only the first part of a split fill could settle | Collateral is tracked by amount, not as one on/off lock | 2, 5 |
