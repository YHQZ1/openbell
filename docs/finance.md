# Finance, in plain words

Terms are added as we build the part that needs them.

## The people

**Exchange.** Runs the marketplace and matches other people's orders. It does not take sides. Openbell is this.

**Broker.** Passes ordinary investors' orders to the market.

**Market maker.** A firm that keeps offering to both buy and sell. It hopes to earn the small gap between the two prices, many times over. Because of it, there is usually someone to trade with.

**Clearing house.** Steps in after a trade to make sure the shares and the money change hands. For US stocks this is a separate company, not the exchange.

## Orders

**Order.** "I want to buy 100 shares of Apple, paying at most $200." It has a side (buy or sell), a quantity and a price.

**Limit order.** Names the worst price you will accept.

**Market order.** "Fill me now, at whatever price is available."

**Buy now.** Openbell's button for "I want it now". It is an IOC order with a limit a little above the best ask, so it trades at once, but never at a price far from what was on the screen. A market order has no such guard: in a thin book it can pay almost anything. Selling now is the same, just below the best bid.

**Client order id.** A short label the sender puts on an order, which the exchange repeats back. Openbell uses it to recognise a click it has already carried out.

**Day order.** Waits until the market closes, unless it trades or is cancelled first.

**Immediate or cancel (IOC).** Trades what it can at once. The rest is cancelled and never waits.

**Round lot.** The standard trading unit for a stock, often 100 shares.

**Hidden order.** An order that is not shown to the public. We see its trades but never see it waiting. The Nasdaq feed also does not say whether the buyer or the seller was the one waiting.

**Tick.** The smallest step a price can be quoted in. For US stocks it is one cent at $1 and above, and one hundredth of a cent below $1.

**Stub quote.** An order at a price nobody expects to trade at, such as selling at $199,999. It keeps a side of the book from being empty, and makes the spread look enormous.

## The order book

The orders still waiting, for one stock:

```
  SELLERS (asks)     200.03   500 shares
                     200.02   300 shares   <- best ask
  ---------------- spread: 0.02 ----------------
  BUYERS  (bids)     200.00   400 shares   <- best bid
                     199.99   900 shares
```

**Bid and ask.** A bid is an offer to buy. An ask is an offer to sell.

**Spread.** The gap between the best bid and the best ask. A small spread means it is cheap to trade.

**Depth.** How many shares are waiting at each price.

**Depth heatmap.** A picture of depth over time. Time runs across, price runs up, and a brighter spot means more shares waiting at that price. A long bright line is a large amount of shares that stayed at one price.

**Locked.** The best bid equals the best ask. A buyer and a seller are asking for the same price, yet have not traded.

**Crossed.** The best bid is above the best ask. Someone offers to pay more than someone else is asking.

While an exchange is matching orders, its own book should show neither, because those two orders would trade. It can happen when orders are collected without being matched, such as before an auction or during a halt. Otherwise it points to a mistake in how we rebuilt the book.

**Price level.** All the orders waiting at one price, in the order the exchange accepted them.

**Price-time priority.** The best price trades first. At the same price, whoever arrived first trades first. The first version of this project got this wrong.

**Cancel and replace.** An order's owner can take it back, shrink it, or swap it for one with a new price or size. Shrinking keeps its place in line. Replacing sends it to the back, because otherwise a trader could hold a good place and change the terms later.

## Trades

**Trade, or fill.** A buyer and a seller agree. If you send "buy 300 at 200.02" to the book above, you take the best ask and that line disappears.

**Partial fill.** Only some of an order trades. The rest keeps waiting.

**Maker and taker.** The maker's order was already waiting. The taker's order arrived and matched it.

**Volume.** How many shares traded.

**Last price.** The price of the most recent trade. Before a stock has traded that day, there is none.

**Previous close.** The price a stock ended the last trading day at. Daily change is measured from it. A recording of one day does not contain it.

**Setting money aside.** When you place an order to buy, the most it can cost is locked, so you cannot spend the same money twice. Whatever is not needed is freed when the order trades or is cancelled. Selling locks shares in the same way.

**Settlement.** The moment the money and the shares really change hands. For US stocks it is one business day after the trade.

**Self-trade.** Your buy order meets your own sell order. Exchanges offer ways to prevent it, because it makes a stock look busier than it is.

**Short selling.** Selling borrowed shares, hoping to buy them back for less.

**Most orders never trade.** In the first 386,783 messages of one real day there were 70,132 new orders, 60,048 deletions and only 186 trades against visible orders. That was before normal trading hours, but it shows where the work is: adding and removing orders.

**Portfolio.** What an account has: its cash, the shares of each stock, the orders still waiting and the trades made. Part of the cash and shares may be set aside for the waiting orders.

**Worth.** The cash plus every share counted at its latest price. It moves as prices move, even when you do nothing. Selling everything might bring less, because there may not be enough buyers at that price.

## How our bots trade

**Quote.** A price someone is offering to trade at. To "quote both sides" is to keep a bid and an ask waiting at the same time.

**Fair price.** What a trader believes a share is worth right now. Nobody knows the true value, so it is an estimate that moves as people trade.

**Making a market.** A market maker puts a bid a little under its fair price and an ask a little over it. If one taker sells to it at 99.98 and another buys from it at 100.02, it has earned 4 cents a share. The gap pays for the risk of the next paragraph.

**Inventory.** The shares a market maker is holding. It does not choose what it ends up with: if takers keep selling, it keeps buying. A large pile loses money if the price then falls.

**Leaning.** A maker that holds too many shares moves both its prices down a little. Its ask becomes cheaper, so others buy from it, and its bid becomes less attractive, so it buys less. With too few shares it moves both up.

**Taker.** A trader who wants to trade now and accepts the price on offer. Our takers send IOC orders, so nothing of theirs waits in the book. The makers' gain from the spread is the takers' cost.

**Levels, and why several.** A maker usually offers at several prices on each side, more shares further from the middle. One large order then moves the price a few steps instead of finding nothing left.

## The trading day

**Pre-market.** Trading before the official open. Our sample slice covers only this. Nasdaq takes orders from 4:00 in the morning.

**Regular hours.** 9:30 in the morning to 4:00 in the afternoon, in New York.

**After hours.** Trading after the close, until 8:00 in the evening. Before and after regular hours fewer people trade, so books are thin and spreads wide.

**Our trading day.** Openbell has no official hours. The market is open all day, and a day is the date in UTC. At midnight it closes, waiting orders are cancelled, and everyone who joined starts the next day with the cash and shares they ended with.

**Opening bell.** The start of normal trading, 9:30 in the morning in New York. The project is named after it.

**Halt.** Trading in a stock is stopped for a while, for example before major news.
