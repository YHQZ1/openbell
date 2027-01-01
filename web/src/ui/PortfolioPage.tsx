import { useEffect, useState, type ReactNode } from 'react';
import { orderKey, type Desk } from '../account/desk';
import type { Quotes } from '../account/quotes';
import type { Account, Portfolio } from '../account/types';
import { formatClock, formatMoney, formatPrice, formatShares } from '../view/format';
import { pastTrades, summary, symbolsHeld, waitingOrders, WHO } from '../view/portfolio';
import { MISSING } from '../view/status';
import { Gate } from './Gate';
import { Link } from './Link';
import { useDesk } from './useDesk';
import { usePrices } from './usePrices';

const TRADES_SHOWN = 50;
const NANOS_PER_MILLI = 1_000_000;

interface Props {
  readonly desk: Desk;
  readonly quotes: Quotes | undefined;
}

export function PortfolioPage({ desk, quotes }: Props) {
  useEffect(() => {
    document.title = 'Openbell · portfolio';
  }, []);
  return (
    <Gate desk={desk} what="your portfolio">
      {() => <Contents desk={desk} quotes={quotes} />}
    </Gate>
  );
}

function Contents({ desk, quotes }: Props) {
  const portfolio = useDesk(desk, (state) => state.portfolio);
  const exchange = useDesk(desk, (state) => state.exchange);
  const prices = usePrices(quotes, symbolsHeld(portfolio));

  if (!portfolio) {
    return (
      <div className="message">
        <p role="status">Reading your portfolio…</p>
      </div>
    );
  }
  return (
    <div className="portfolio">
      <h1 className="hidden">Portfolio</h1>
      {exchange !== 'ready' && (
        <p className="banner" role="status">
          {exchange === 'catching_up'
            ? 'Catching up with the exchange. These are the last figures known.'
            : 'The exchange is away. These are the last figures known.'}
        </p>
      )}
      {!quotes && (
        <p className="banner">
          Latest prices need the live market, so the worth of shares is not shown.
        </p>
      )}
      <AccountColumn title="You" account={portfolio.browser} prices={prices}>
        Your account is still being opened.
      </AccountColumn>
      <AccountColumn title="Your bot" account={portfolio.bot} prices={prices}>
        Your bot has no account yet. <Link to="/bot">Make a key</Link> to open one.
      </AccountColumn>
      <div className="side-column">
        <Waiting desk={desk} portfolio={portfolio} />
        <section className="key-card">
          <h2>Your bot’s key</h2>
          <p className="muted">
            Shown once, when you make it. Making a new one switches the old one off.
          </p>
          <Link to="/bot" className="button">
            Manage the key
          </Link>
        </section>
      </div>
      <Past portfolio={portfolio} />
    </div>
  );
}

interface ColumnProps {
  readonly title: string;
  readonly account: Account | undefined;
  readonly prices: ReadonlyMap<string, number>;
  readonly children: ReactNode;
}

function AccountColumn({ title, account, prices, children }: ColumnProps) {
  if (!account) {
    return (
      <section className="holdings">
        <h2>{title}</h2>
        <p className="muted">{children}</p>
      </section>
    );
  }
  const { positions, total } = summary(account, prices);
  return (
    <section className="holdings">
      <h2>{title}</h2>
      <p className="total">
        <span className="hidden">Worth </span>
        {total === undefined ? MISSING : formatMoney(total)}
      </p>
      <p className="muted">
        {formatMoney(account.cash)} in cash
        {account.cashSetAside > 0 &&
          `, of which ${formatMoney(account.cashSetAside)} is set aside for waiting orders`}
      </p>
      {positions.length === 0 ? (
        <p className="muted empty">No shares.</p>
      ) : (
        <table>
          <thead>
            <tr>
              <th scope="col">Stock</th>
              <th scope="col">Shares</th>
              <th scope="col">Price</th>
              <th scope="col">Worth</th>
            </tr>
          </thead>
          <tbody>
            {positions.map((held) => (
              <tr key={held.symbol}>
                <th scope="row">{held.symbol}</th>
                <td>
                  {formatShares(held.shares)}
                  {held.setAside > 0 && (
                    <span className="muted small"> ({formatShares(held.setAside)} set aside)</span>
                  )}
                </td>
                <td>{held.price === undefined ? MISSING : formatPrice(held.price)}</td>
                <td>{held.worth === undefined ? MISSING : formatMoney(held.worth)}</td>
              </tr>
            ))}
          </tbody>
        </table>
      )}
    </section>
  );
}

function Waiting({ desk, portfolio }: { readonly desk: Desk; readonly portfolio: Portfolio }) {
  const cancelling = useDesk(desk, (state) => state.cancelling);
  const ready = useDesk(desk, (state) => state.exchange === 'ready');
  const orders = waitingOrders(portfolio);

  return (
    <section aria-labelledby="waiting-title">
      <h2 id="waiting-title">Waiting orders</h2>
      {orders.length === 0 ? (
        <p className="muted empty">No order is waiting.</p>
      ) : (
        <table>
          <thead>
            <tr>
              <th scope="col">Stock</th>
              <th scope="col">Order</th>
              <th scope="col">Price</th>
              <th scope="col">
                <span className="hidden">Cancel</span>
              </th>
            </tr>
          </thead>
          <tbody>
            {orders.map((order) => {
              const key = orderKey(order.whose, order.number);
              const verb = order.side === 'buy' ? 'Buy' : 'Sell';
              const sent = cancelling.has(key);
              return (
                <tr key={key}>
                  <th scope="row">
                    {order.symbol}
                    {order.whose === 'bot' && <span className="muted small"> bot</span>}
                  </th>
                  <td className={`${order.side}-text`}>
                    {verb} {formatShares(order.open)}
                    {order.filled > 0 && (
                      <span className="muted small"> ({formatShares(order.filled)} done)</span>
                    )}
                  </td>
                  <td>{formatPrice(order.price)}</td>
                  <td>
                    <button
                      type="button"
                      className="small-button"
                      disabled={sent || !ready}
                      aria-label={`Cancel ${order.whose === 'bot' ? 'the bot’s ' : ''}${verb.toLowerCase()} ${formatShares(order.open)} ${order.symbol} at ${formatPrice(order.price)}`}
                      onClick={() => {
                        desk.cancel(order.whose, order.number);
                      }}
                    >
                      {sent ? 'Sent' : 'Cancel'}
                    </button>
                  </td>
                </tr>
              );
            })}
          </tbody>
        </table>
      )}
    </section>
  );
}

function Past({ portfolio }: { readonly portfolio: Portfolio }) {
  const [shown, setShown] = useState(TRADES_SHOWN);
  const trades = pastTrades(portfolio);

  return (
    <section className="past" aria-labelledby="past-title">
      <h2 id="past-title">Past trades today</h2>
      {trades.length === 0 ? (
        <p className="muted empty">Nothing has traded today.</p>
      ) : (
        <table>
          <thead>
            <tr>
              <th scope="col">Time (UTC)</th>
              <th scope="col">Who</th>
              <th scope="col">Trade</th>
              <th scope="col">Stock</th>
              <th scope="col">Price</th>
            </tr>
          </thead>
          <tbody>
            {trades.slice(0, shown).map((trade, index) => (
              <tr key={trades.length - index}>
                <td>{formatClock(Math.floor(trade.time / NANOS_PER_MILLI))}</td>
                <td>{WHO[trade.whose]}</td>
                <td className={`${trade.side}-text`}>
                  {trade.side === 'buy' ? 'Bought' : 'Sold'} {formatShares(trade.shares)}
                </td>
                <td>{trade.symbol}</td>
                <td>{formatPrice(trade.price)}</td>
              </tr>
            ))}
          </tbody>
        </table>
      )}
      {trades.length > shown && (
        <button
          type="button"
          onClick={() => {
            setShown(shown + TRADES_SHOWN);
          }}
        >
          Show more ({formatShares(trades.length - shown)} left)
        </button>
      )}
    </section>
  );
}
