# The web service

`bins/web` logs people in with GitHub and trades for them. Its [pages](pages.md) are in `web/`. What it is for is in the [design](stage-2-people.md).

It talks to the exchange through the [private door](stage-2-people.md#how-the-two-programs-talk). Most of its tests use a pretend exchange that runs the real matching engine, because it can be made to fail at exact moments. `real.rs` uses the real one. GitHub is always a pretend one, so a real login has not been tried yet.

## Running it

Copy [`example.json`](../bins/web/example.json) to `bins/web/config.json`, which git ignores, and fill it in. Then:

```bash
cargo run --release -p openbell-web -- --config bins/web/config.json
```

It listens on this machine only. It needs Postgres, with a database that already exists, and creates its own tables.

| Field | Meaning |
|---|---|
| `port` | Where to listen. 0 picks a free one |
| `origin` | The address the pages are opened at. Only requests from it may change anything. Plain `http` is accepted only for this machine, and then the cookies are not marked Secure |
| `database` | The Postgres address |
| `github` | The OAuth app's id and secret, and GitHub's three addresses. In the app's settings the callback address is the origin followed by `/auth/callback` |
| `door`, `feed` | Where the exchange is, and the two logins |
| `session_seconds` | How long a login lasts. Seven days if left out |
| `status` | The [status ports](replication.md#asking-a-machine-how-it-is) of A, B and C, as one string with commas. Left out, [the machines](#watching-the-three-machines) are not watched. `market.sh --machines` fills it in |

## Logging in

1. `GET /auth/login` makes a one-time value, the `state`, puts it in a cookie and sends the browser to GitHub.
2. GitHub sends the browser back to `/auth/callback` with the same `state` and a code.
3. The service checks that the `state` matches the cookie and has not been used, trades the code for a token, and asks GitHub who this is.
4. It keeps the GitHub id and username, throws the token away, and sets a session cookie.

No scopes are asked for. GitHub also gets a PKCE challenge: a hash of a secret that only this service knows, which must be shown when the code is traded in, so a stolen code is useless. States live in memory for 10 minutes, so a restart in the middle of a login means starting it again.

The first login gives a person an account number for the browser. It is a random even number from 1,000 to 999,998, and the odd number after it is their bot's. Random rather than counted, so that a wiped database is unlikely to hand a new person an account that the exchange's log already holds.

## Routes

Every request needs the session cookie, except the two under `/auth` that start a login and `GET /api/machines`. A request that changes something must carry an `Origin` header equal to `origin`, and so must the WebSocket. No answer may be cached.

| Route | What it does |
|---|---|
| `GET /auth/login` | Starts a login |
| `GET /auth/callback` | Finishes it, then sends the browser to `/`, or to `/login-failed?why=` with `login_failed`, `full` or `broken` |
| `POST /auth/logout` | Ends this session and closes its pages |
| `GET /api/me` | `{username, exchange, day, browser_account, bot_account, key}`. `exchange` is `away`, `catching_up` or `ready`. `key` says whether a bot key is on |
| `GET /api/portfolio` | `{exchange, day, browser, bot}`, each account as below, or `null` |
| `POST /api/orders` | Places an order |
| `POST /api/cancel` | Cancels a waiting order |
| `POST /api/key` | Makes or replaces the bot key. Answers `{username, key}` once |
| `DELETE /api/key` | Switches the key off |
| `GET /api/live` | A WebSocket of this person's replies |
| `GET /api/machines` | What the [three machines](#watching-the-three-machines) say. No login |

### Numbers

Money and prices are whole numbers of ten-thousandths of a dollar, so `2000200` is $200.02. Nothing is ever a fraction.

### Placing an order

```json
{"click": "a8Kd03mQz7LpXe", "day": "OB20270101", "symbol": "AAPL",
 "side": "buy", "shares": 30, "type": "now"}
```

- `click` is exactly 14 letters and digits, chosen at random by the browser.
- `day` is the `day` that `/api/me`, `/api/portfolio` or the WebSocket gave. It names the exchange's trading day.
- `type` is `now` or `limit`. A limit order also has `price`, and a `now` order must not.

A `now` order is immediate-or-cancel, with a limit 5% past the best price on the other side: rounded down for a buy and up for a sell, to a whole [tick](finance.md#orders). If nobody is on the other side, nothing is sent.

### Cancelling

```json
{"day": "OB20270101", "account": "bot", "order": 7}
```

`account` is `browser` or `bot`, always your own. `order` is the order's `number`.

### Answers

| Status | Body | Meaning |
|---|---|---|
| 202 | `{"status": "sent"}` | Sent to the exchange. Not yet confirmed |
| 200 | `{"status": "accepted", "order": {...}}` | This click was already carried out. `order` is it now |
| 200 | `{"status": "rejected", "reason": ...}` | This click was already refused |
| 200 | `{"status": "not_waiting"}` | There is no such waiting order to cancel |

Errors are `{"error": code, "message": words}`:

| Code | Status | Meaning |
|---|---|---|
| `bad_request` | 400 | The request is malformed |
| `not_logged_in` | 401 | No session, or it has expired |
| `other_origin` | 403 | Not sent from our own pages |
| `unknown` | 404 | No such stock |
| `nobody_to_trade_with` | 409 | A `now` order with an empty other side. Nothing was sent |
| `old_day` | 409 | Meant for an earlier trading day. Nothing was sent |
| `too_fast` | 429 | More than 10 orders, cancels and key changes in one second |
| `too_many_pages` | 429 | 8 pages are already open |
| `account_opening` | 503 | The exchange has not yet opened the account. Nothing was sent |
| `prices_away` | 503 | The price feed is away. Nothing was sent |
| `exchange_away` | 503 | This request sent nothing |
| `not_confirmed` | 503 | The connection failed while sending. Send the same click again to find out |
| `broken` | 500 | A fault here |

### An account

```json
{"account": 1000, "cash": 999400000, "cash_set_aside": 0,
 "shares": [{"symbol": "AAPL", "shares": 3, "set_aside": 0}],
 "orders": [], "trades": []}
```

An order is `{number, symbol, side, price, shares, open, filled, state}`, and `state` is `waiting` or `done`. A trade is `{order, symbol, side, shares, price, time}`, with `time` in nanoseconds since the trading day's midnight. The newest 500 trades are kept.

## The WebSocket

Nothing needs to be sent to it. The service sends:

| Message | Meaning |
|---|---|
| `{"type": "exchange", "status", "day"}` | Sent first, and whenever either changes |
| `{"type": "order", "account", "number", "click", "order", "what", ...}` | Something happened to one of your orders |
| `{"type": "not_confirmed", "click"}` | The exchange never received this click. Send it again |
| `{"type": "refresh"}` | Read the portfolio again |

`what` is `accepted`, `replaced`, `filled` (with `shares` and `price`), `cancelled` (with `shares` and `reason`) or `rejected` (with `reason`). Reasons for a rejection are `market_closed`, `invalid_quantity`, `unknown_stock`, `invalid_price`, `not_enough_money_or_shares` and `other`. Reasons for a cancel are `market_closed`, `nothing_left_to_trade`, `would_trade_with_yourself` and `asked`. `click` is `null` for a bot's order.

A page that reads slowly holds up nobody. Each person has a queue of 256 messages, and a page that falls further behind loses the oldest and is told to `refresh`. A send that is stuck for 10 seconds closes the page.

A page should send a click again when it hears `not_confirmed`, and also when it reconnects with clicks still unanswered, because a message sent while it was away is gone.

## How a click survives a crash

The browser chooses the click id, and the service puts it into the order's **client order id**, the 14-character field that OUCH carries for the client's own use. The exchange saves it in its log and repeats it in its reply. So the only record of which clicks happened is the exchange's log, which is also the record of what they did. Nothing about a click is written to Postgres, so the two can never disagree.

A random id of 14 letters and digits has 62^14, about 10^25, possibilities, so two clicks do not collide by chance. Ids are compared within one account and one day, so another person using the same id changes nothing.

OUCH also numbers each order, and the [engine ignores a number it has already handled](stage-2-exchange.md#how-orders-come-in). The service gives a click the next number after everything it has heard and everything it has sent. A click sent again before it was confirmed gets either the same number or nothing at all.

| Where it fails | What happens |
|---|---|
| Before the order is sent | Nothing happened. Sending the click again places it |
| The service dies after sending | On restart it reads the stream and finds the click. Sending it again returns the result |
| The connection drops after sending, and the exchange has the order | As above, once reconnected |
| The connection drops and the exchange never got it | After reconnecting, the click is not in the stream, and pages hear `not_confirmed` |
| The service dies and the exchange never got it | The browser sends it again. It is not in the stream, so it is placed |
| The same click is sent while the first is on its way | `sent`, and nothing more is sent |
| A new trading day starts | The old click's `day` no longer matches: `old_day`, and nothing is sent |

Why `day` is needed: the stream starts again each day, so yesterday's clicks are not in it, and a late resend would otherwise buy twice.

The browser must send the same body again, with the same `click` and `day`. A new `click` is a new order. Restarting the exchange on the same day changes nothing, because its log brings back the same stream.

Cancelling needs no click id: cancelling twice does no more than cancelling once.

## How it follows the exchange

When it starts, the service reads its stream from message 1 and builds every portfolio from it. After a lost connection it asks for the message after its last one and carries on with what it has. Until it has caught up it answers with what it knew before, and sends no orders. Then it:

1. Sends `Join` for every account in Postgres that the stream did not show, each with $100,000. A crash between saving a person and opening their account is repaired here.
2. Sends every bot key, then `KeysReady`.

To learn how much there is to read, it first logs in asking for a message number far beyond the end, which is answered with the next number. Then it logs in again from 1.

A new session name means a new trading day, read from message 1. So does a stream whose last message no longer matches. A message that does not fit what came before makes the service drop the connection and read everything again. It sends a heartbeat every second and gives up on a connection that is silent for 5 seconds, or 3 with several machines.

`door.address` and `feed.address` each take one address or [several](replication.md#how-a-client-finds-the-leader).

Prices for `now` orders come from the public feed, which the service follows separately, rebuilding the books as the [market data service](code-guide.md#the-market-data-service) does.

## Watching the three machines

The service asks each status port for its line, waits at most 500 ms, and asks again 200 ms later. It does this whether or not anyone is looking, and answers `GET /api/machines` from what it last heard, so more viewers do not mean more questions.

```json
{"watching": true, "trading": true,
 "machines": [{"name": "A", "state": "silent"},
              {"name": "B", "state": "leader", "term": 5, "saved": 1234, "confirmed": 1230, "behind": 0},
              {"name": "C", "state": "follower", "term": 5, "saved": 1230, "confirmed": 1230, "behind": 4}],
 "takeover": {"from": "A", "to": "B", "took_ms": 640, "at": 1798863577576}}
```

Without `status` the answer is `{"watching": false}`.

| Question | Answer |
|---|---|
| Who leads? | A machine that says it leads and has the highest term heard. A frozen leader that wakes still says it leads, with a lower term, and is shown as following |
| How far behind is a machine? | The leader's last saved number less its own. `null` when there is no leader |
| What is a takeover? | A different machine taking orders in a higher term than the last one heard taking them |
| How long did it take? | From the last time the old leader was heard taking orders to the first time the new one was. Both are heard up to about 200 ms late, so it is near, not exact |
| `at` | When it was heard, in milliseconds since 1970 |

When no machine answers, the terms and the leader are forgotten, because the next ones heard may be a new market that counts from 1. So the first leader after that is not reported as a takeover. The last takeover is kept until the service stops.

## What Postgres holds

The tables are in [the migration](../bins/web/migrations/0001_people.sql).

| Table | Columns |
|---|---|
| `people` | GitHub id, username, browser account number, whether a bot account exists, and the SHA-256 of the bot key if one is on |
| `logins` | SHA-256 of the session token, GitHub id, and when it expires |

No money, shares, orders or clicks. No email, password, GitHub token, session token or key. Every query uses parameters.

A bot key is 10 capital letters and digits. The [design](stage-2-people.md#how-the-two-programs-talk) says why that is short and what has to change before hosting.

## Where the door's rules say nothing

The real exchange does all of these.

| Question | What the service assumes |
|---|---|
| How does a client learn where the stream ends? | A login asking for a number not yet reached is answered with the next one, as the [exchange does for its other ports](code-guide.md#where-the-design-says-nothing) |
| What does a second connection to the door get? | It is refused. The service tries again for about a second |
| May `Key` or `KeyOff` name an account that was never joined? | It does not try. It sends `Join` first |
| Can orders from a dropped connection still be handled after the next one is accepted? | Perhaps. Either way no click is carried out twice |
| Can a reply name an account that was never announced with `Joined`? | No. The service would drop the connection and read again, for ever. The exchange could do it only after refusing a `Join` because all the money in it would no longer fit in 64 bits |
| How often must the exchange send a heartbeat? | More often than every 5 seconds |

## Limits

| What | Limit |
|---|---|
| People | 1,000 |
| Orders, cancels and key changes by one person | 10 a second |
| Pages open by one person | 8 |
| A request body | 4,096 bytes |
| A message from a page | 1,024 bytes |
| Logins waiting to come back from GitHub | 10,000, after which the oldest is forgotten |
