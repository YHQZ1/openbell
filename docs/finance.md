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

**Round lot.** The standard trading unit for a stock, often 100 shares.

**Hidden order.** An order that is not shown to the public. We see its trades but never see it waiting.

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

While an exchange is matching orders, its own book should show neither, because those two orders would trade. It can happen when orders are collected without being matched, such as before an auction. Otherwise it points to a mistake in how we rebuilt the book.

**Price level.** All the orders waiting at one price, in the order they arrived.

**Price-time priority.** The best price trades first. At the same price, whoever arrived first trades first. The first version of this project got this wrong.

**Cancel and replace.** An order's owner can take it back, shrink it, or swap it for one with a new price or size. Shrinking keeps its place in line. Replacing sends it to the back, because otherwise a trader could hold a good place and change the terms later.

## Trades

**Trade, or fill.** A buyer and a seller agree. If you send "buy 300 at 200.02" to the book above, you take the best ask and that line disappears.

**Partial fill.** Only some of an order trades. The rest keeps waiting.

**Maker and taker.** The maker's order was already waiting. The taker's order arrived and matched it.

**Volume.** How many shares traded.

**Most orders never trade.** In the first 386,783 messages of one real day there were 70,132 new orders, 60,048 deletions and only 186 trades against visible orders. That was before normal trading hours, but it shows where the work is: adding and removing orders.

## The trading day

**Pre-market.** Trading before the official open. Our sample slice covers only this.

**Opening bell.** The start of normal trading, 9:30 in the morning in New York. The project is named after it.

**Halt.** Trading in a stock is stopped for a while, for example before major news.
