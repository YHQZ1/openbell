# Stage 2, second part: people

**Status:** approved by the owner on 1 January 2027, with all four choices as recommended. Built. The owner logged in with the real GitHub on 2 January 2027.

Bots already trade on [our exchange](stage-2-exchange.md), and anyone running it can watch. This part lets a person log in, trade with play money, and connect a bot of their own.

**The claim we want to prove:** a person's click is as safe as a bot's order. It is never lost once confirmed, and it never happens twice, even if a program dies halfway.

## What a person sees

1. **Landing page.** What Openbell is, and a live market. Watching never needs a login.
2. **Log in with GitHub.** There is no password of ours to forget or leak. We keep the GitHub id and username, and do not ask for the email address.
3. **An account with $100,000 of play money** and no shares.
4. **Buy and sell** in the terminal, next to the order book.
5. **Portfolio.** Cash, shares, waiting orders with a cancel button, and past trades.
6. **A key for your own bot.**

## One click, from start to finish

Asha presses Buy for 30 shares. The cheapest seller wants 200.02.

1. **Browser.** It shows the most this can cost, and gives the click its own id.
2. **Web service.** It checks that Asha is logged in, gives the order the next request number, and sends it to the exchange in OUCH, as a bot would.
3. **Exchange.** It numbers, saves and matches the order, exactly as today.
4. **Back to Asha.** The reply goes to the browser: "30 bought at 200.02".

The browser says "sent" until step 4, and never "bought" before the exchange says so.

**Pressing twice is safe.** The click's id travels with the order and comes back in the accepted reply. If the browser sends the same click again, the service answers with what already happened.

**Two kinds of order:**

- **Buy now:** an IOC order with a limit 5% past the best price. What cannot trade at once is cancelled.
- **Limit:** you name the price, and the order waits until it trades, you cancel it or the day ends.

## How the parts fit

```
browser --HTTPS, WebSocket--> bins/web --OUCH--> bins/exchange
                                 |
                                 +--> Postgres: people, logins, keys

your bot --OUCH-----------------------------> bins/exchange
```

`bins/web` is new. The exchange, its matching and its log keep their rules.

| Fact | Who owns it |
|---|---|
| Who a person is, their logins, which account is theirs | Postgres |
| Money, shares and orders | The engine, and only the engine |

The service works out each portfolio from the exchange's numbered replies and never stores a balance. After a restart it reads the replies again. This avoids the stale balances of [version one](lessons-from-v1.md).

### Changes to the exchange

Today every account is written in a config file before the exchange starts, so nobody can join while it runs.

- **A private door for the web service.** It can open an account, trade for the accounts it opened, and tell the exchange which bot keys are valid. It accepts connections only from the same machine.
- **One new command, `Join`**, opens an account and gives it its first money in one step. Two steps could fail in between, or pay twice when resent. A second `Join` for the same account is refused.
- **Keys stay out of the log**, because the log is kept forever. The service sends the list each time it connects. Until the list arrives, the exchange hangs up on bots instead of telling them that their key is wrong, so they try again.
- **A new trading day.** See choice 1.

### Staying safe

- Login uses GitHub's standard flow, with a one-time value so that nobody can slip their login into your browser.
- The login cookie cannot be read by scripts on the page. Postgres keeps only a hash of it, and of each bot key.
- Requests that change anything are accepted only from our own page.
- Each person can send 10 orders a second from the browser. At most 1,000 people can join until we have measured more.
- A bot key is shown once, and can be replaced or switched off.

## Choices made

1. **What happens at midnight?** Each trading day has its own log, and a new log starts from the config file. As things stand, everyone's money would reset every day.
   **People's accounts carry over.** At midnight UTC the market closes and waiting orders are cancelled. The new log begins with each person's closing cash and shares. The bots in the config file start each day from the config again, so the market makers never run out of stock to sell.
2. **Does your bot share your money?**
   **No.** Each account numbers its orders upwards, so a bot and a browser using one account would trip over each other. Each person gets one account for the browser and one for a bot, each with its own $100,000. The portfolio page shows both.
3. **How do people log in?**
   **GitHub only.** The people likely to try this have it. Google can be added later.
4. **Where does it run?**
   **Only on the owner's machine for now.** A public site costs money and needs encryption in front of the bots' port, because OUCH sends keys as plain text. That gets its own decision once this works.

## How the two programs talk

Agreed before building, so that both sides can be built at once.

**The private door** is a third port, 7902, using SoupBinTCP like the other two. Its username and password come from the config file, as `door`. Without that entry there is no door. One connection at a time. The messages are in [`door.rs`](../crates/protocol/src/door.rs):

| The service sends | Meaning |
|---|---|
| `Join` | Open this account with this much cash |
| `Order` | An OUCH message from this account |
| `Key` | This account's bot key is valid. Carries its hash. Replaces any earlier key |
| `KeyOff` | This account has no valid key. Its bot is disconnected, and its waiting orders stay |
| `KeysReady` | The list is complete. Bots can log in from here on |

| The exchange sends | Meaning |
|---|---|
| `Joined` | The account exists, with this much cash |
| `Holds` | It also starts with these shares. Sent on a new day |
| `JoinRefused` | That account was already open |
| `Order` | An OUCH reply for this account, whether the order came through the door or from a bot |

- Everything the exchange sends is one numbered stream, and starts from 1 each day. Reading it from the start gives every person's money, shares and orders.
- On a new day it begins with `Joined` and `Holds` for everyone.
- **Account numbers:** the config file uses 1 to 999, and the door 1,000 to 999,999. The door is closed on a request for any other account.
- **Cash** is in ten-thousandths of a dollar, as in the engine.
- **A bot logs in** on the normal order port. Its username is its account number. Its key is 10 random letters and digits, all that SoupBinTCP has room for. The hash is SHA-256 of the key in capitals.
- After the service connects, the previous list of keys stays valid until `KeysReady`. A list is never mixed with an older one.

Ten characters is short for a secret. Guessing one through the login is hopeless, but someone who stole the database could work keys out from their hashes in days. That is acceptable for play money on one machine, and has to be looked at again before hosting.

## Settled while building

The exchange's part, step 1 below, is built. Where the section above left something open:

- A `Join` is refused both for an account that is open and for cash that would overflow the exchange's total. Both answer `JoinRefused`.
- A key replaced by the same key disconnects nobody. `KeyOff` acts at once, also in the middle of a list.
- A list cut off before `KeysReady` is thrown away. Keys are not part of a trading day, so they stay valid over midnight.
- On a new day everyone starts the new stream in account number order, each `Joined` followed by its `Holds`.
- The exchange ends the old day's connections with SoupBinTCP's end of session. The service logs in again for the new session.

## Build order

1. The exchange: `Join`, the private door, and the new trading day.
2. At the same time: `bins/web` with login, tested against a pretend GitHub.
3. The look: colours, logo and page drawings, for the owner to choose from.
4. Buying, selling and the portfolio, then the landing page.
5. Bot keys.

## Needed from the owner

**A GitHub OAuth app**, which is free and made in the owner's GitHub settings. Its secret stays in a file that git ignores. Only trying the real login needs it, so it can wait until step 2 is done.

## Left out

Other logins, email, a public leaderboard, real money, moving money between accounts, and hosting. Trading between your own two accounts is possible and not prevented. Spotting that kind of fake activity is stage 5.

## Done when

- [ ] A person can log in, buy, sell, cancel and see a correct portfolio in a real browser.
- [x] Killing the web service or the exchange at random moments loses no confirmed click and repeats none.
- [x] Every portfolio matches the engine's own balances after random trading.
- [x] Nobody can see or touch another person's account.
- [x] Cash and shares are the same before and after midnight, and replaying both logs agrees.
- [x] A bot with a key trades, and stops when its key is switched off.
