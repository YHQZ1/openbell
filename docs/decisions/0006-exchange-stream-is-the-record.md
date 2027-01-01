# 6. The exchange's stream is the only record of trading

**Status:** accepted, January 2027

## Situation

The web service has to show each person's money, shares and orders, and must not carry out a click twice. It could keep these in Postgres, or work them out from the exchange's numbered replies.

## Choice

Work them out. Postgres holds who a person is and nothing about trading. A click's id travels inside the order, so the exchange's log records it.

A copy in Postgres would have to change in step with the exchange, and no transaction spans both. A crash between the two would leave them disagreeing.

## What we give up

- The service reads the whole day's stream again on every connection, which takes longer as the day grows.
- Trades and clicks from earlier days are gone from the portfolio.
- A click id can only be as long as OUCH's client order id, 14 characters.

## What would change our mind

Reading a day's stream taking too long, or people needing their history across days. Either would mean saving snapshots built from the stream, still not a second source of truth.
