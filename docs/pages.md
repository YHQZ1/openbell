# The pages

The pages in `web/` are what people see: a front page, the market with buying and selling, the portfolio, the bot key, and the three machines. They get everything from two services: the [web service](web-service.md) for the login, orders and portfolios, and [market data](marketdata.md) for prices.

| Address | What is there | Needs a login |
|---|---|---|
| `/` | The headline, one stock's book from the live feed, three recorded results | No |
| `/market` | The terminal, with a buy and sell ticket when the market is the live one | Only to trade |
| `/portfolio` | Your account and your bot's, waiting orders, today's trades | Yes |
| `/bot` | Make, replace and switch off the bot's key | Yes |
| `/machines` | Which of the [three machines](replication.md) leads, how far each has got, and the last takeover. It only shows | No |
| `/login-failed` | Why a login did not finish. The web service sends the browser here | No |

## Running them

Once, [set up GitHub and a database](#setting-up-logins). Then, in one terminal:

```bash
./scripts/market.sh
```

and in another:

```bash
pnpm --dir web live
```

Open `http://127.0.0.1:5173`. To a browser `localhost` is a different origin, where logging in would fail, so the pages' server sends it to this address.

Without `bins/web/config.json`, the script starts no web service. The market can still be watched, and the pages say that the web service cannot be reached.

The pages' server passes `/api`, with its WebSocket, and `/auth` on to the web service, so the browser sees one origin and the cookies work. `OPENBELL_WEB_PORT` changes where it passes them (7910), and `OPENBELL_PAGES_PORT` where it listens (5173). If you change the second, change `origin` in `config.json` too.

To watch one machine take over from another, start the first terminal with `./scripts/market.sh --machines` instead, open `/machines`, and stop the leader with `kill` and the process id the script printed.

## Setting up logins

### The GitHub OAuth app

1. On github.com, click your picture, then **Settings**, then **Developer settings** at the bottom of the left column, then **OAuth Apps**.
2. Click **New OAuth App** (**Register a new application** if it is your first).
3. **Application name**: `Openbell (my machine)`. **Homepage URL**: `http://127.0.0.1:5173`. **Redirect URI** (older forms say **Authorization callback URL**): `http://127.0.0.1:5173/auth/callback`. Leave the other boxes as they are.
4. Click **Register application**.
5. Copy the **Client ID**.
6. Click **Generate a new client secret** and copy it. GitHub shows it once.

### The database and the config

With Postgres running:

```bash
createdb openbell
```

If your Postgres came from the installer on postgresql.org, it has a `postgres` user with the password you chose, so use this instead:

```bash
createdb -h localhost -U postgres openbell
```

```bash
cp bins/web/example.json bins/web/config.json
```

In `bins/web/config.json`, which git ignores, fill in `github.client_id` and `github.client_secret`. If your Postgres needs a user or password, put them in `database`, as `postgres://user:password@localhost:5432/openbell`.

Leave the usernames and passwords of `door` and `feed` as they are. `market.sh` copies them from the exchange's config into `target/market/web.json`, which only you can read, and starts the web service with that file. So they cannot disagree. If the script says the exchange config has no `"door"`, that config is older than the door: add the line the message shows.

## How they are built

| Folder | What is in it |
|---|---|
| `src/account/` | Everything about a logged-in person, with no React: requests, checking answers, orders and their states, money |
| `src/view/` | Turning state into words and numbers. `colors.ts` holds every colour |
| `src/ui/` | The React components, one per file |
| `src/app/router.ts` | Which page an address is. About 30 lines, instead of a library |
| `tools/` | `webConfig.js`, which `market.sh` runs, and `oneAddress.ts`, which sends `localhost` to the right address |

`desk.ts` is the centre: one store that holds the login, the portfolio and the orders made in this page, and talks to the web service. The components only read it and call it. It takes `fetch`, the socket, the timers and the random ids as arguments, so tests drive it with fakes and never wait.

**Money** is a whole number of ten-thousandths of a dollar from the service to the screen. A typed price is read digit by digit into that number, never through a decimal. The most a buy-now order can cost uses the same arithmetic as [`price.rs`](../bins/web/src/price.rs).

**Speed.** The market is drawn straight into the page, not through React ([how](code-guide.md#the-terminals-three-sources)). The ticket follows the same rule: only its two price figures change with the market. Measured on 2 January 2027 in headless Chrome on one laptop, the market page with simulated data used 45 ms of main-thread time a second, the same as the terminal before these pages. Logging in made no measurable difference on the live market.

## One click, one order

Each press of the button makes a random 14-character `click` and notes the trading `day`. Both go with the order, and [the exchange carries out a click only once](web-service.md#how-a-click-survives-a-crash). So the page can safely ask again.

| What happens | What the page does |
|---|---|
| The order goes out | Says "Sent". It never says "bought" before the exchange does |
| No answer, `not_confirmed`, or the connection comes back | Sends the same click and day again, waiting longer each time, up to 5 s |
| `exchange_away`, `prices_away`, `account_opening` or `too_fast`, for a click that may have arrived | Keeps asking |
| The same, for a click that certainly did not arrive | Says nothing was sent |
| `old_day`, or a new day begins | Gives up and says so. It never sends that click again |
| A second press while one is unanswered, or within 0.6 s | Ignored |

An order to trade now that is confirmed late takes its 5% limit from the price at that moment, not at the press.

## When things change underneath

| What happens | What the page does |
|---|---|
| `refresh` | Sends unanswered clicks again and reads the portfolio again |
| Exchange `away` or `catching_up` | Says which. The buttons to trade and cancel are off |
| The web service cannot be reached | Says so, and keeps trying. Watching the market is unaffected |
| The login ends | Offers the login. Nothing is sent again after logging in |
| A new trading day | Waiting orders are shown as ended at midnight |

## The bot key

The key is shown once. It is kept only in the memory of the open page, is gone when you leave the page, and is never written to the browser's storage.

## The machines page

While it is open it asks [`/api/machines`](web-service.md#watching-the-three-machines) again half a second after each answer. After 3 seconds without one, or after an answer it cannot read, it says the web service cannot be reached and takes the numbers away, so old ones never look current. Each state has a word and a mark as well as a border, and a screen reader is told when trading or the takeover changes, not each time a number does.

## Not checked

Safari, Firefox, a real phone and a screen reader. An order still unanswered is forgotten if the page is reloaded: the portfolio then shows whether it happened. Screens narrower than 375 pixels squeeze the list of trades.
