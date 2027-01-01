# Lessons from version one

Openbell replaces ESX, a Go exchange built as eight services. An audit found these bugs. Each one becomes a test here.

| What went wrong | Rule in Openbell | Stage | Test |
|---|---|---|---|
| A worse price could trade first, because price and time were packed into one number | Price and arrival order are kept separate | 1 | `regression_a_better_price_goes_first_even_if_it_arrived_last` |
| Cancelled orders stayed in the book and still traded | Cancel removes the order from the book in the same step | 1, 2 | `regression_a_cancelled_order_is_gone_at_once` |
| Filled quantity stored the last fill, not the total | Fills add up; remaining plus filled plus cancelled equals the original | 1, 2 | `regression_partial_fills_add_up_and_keep_the_place_in_line`, and the random days below |
| `price * quantity` overflowed and skipped the risk check | All money arithmetic is checked | 2 | `regression_an_order_too_large_to_pay_for_is_refused_however_large` |
| Unfilled market sells rested in the book at price 0 | Market orders never rest | 2 | The random days below, case "IOC remainder cancelled" |
| An order that tripped the circuit breaker vanished after being accepted | Every accepted order ends in a reported state | 2 | The random days below: every order is waiting, filled or cancelled |
| Balances were cached and went stale | The engine owns balances; nothing else caches them | 2 | `after_ten_thousand_random_trades_every_portfolio_matches_the_engine` |
| Better-price fills left cash locked | Unused collateral is released on every fill | 2 | The random days below, case "fill at a better price" |
| Trades could vanish in a crash before being published | Nothing is acknowledged before it is saved | 2, 3 | `killing_it_under_load_loses_no_confirmed_order`, `nothing_is_sent_until_the_input_is_saved` |
| A redelivered message moved money twice | Every consumer tracks the last number it applied | 2, 5 | `it_resumes_after_the_last_message_and_repeats_none`, `every_click_trades_once_while_the_real_exchange_is_killed` |
| Only the first part of a split fill could settle | Collateral is tracked by amount, not as one on/off lock | 2, 5 | The random days below, case "one order fills several" |

"The random days below" is `the_engine_agrees_with_the_reference` in `crates/engine/tests/suite/matches_reference.rs`. After every command it checks balances, what is set aside, and that each order's waiting, filled and cancelled shares add up. Lessons also marked stage 3 or 5 get more tests there.
