import { useCallback, useEffect, useRef } from 'react';
import type { MarketSource, MarketState } from '../market/types';
import { bookView, type BookRow } from '../view/book';
import { formatPrice, formatShares } from '../view/format';
import { indicator, isStale, MISSING } from '../view/status';
import { setText } from './dom';
import { useFrame, useMarket } from './useMarket';

const ROWS = 9;
const ORDER = Array.from({ length: ROWS }, (_, index) => index);
const FAVOURITE = 'BRASSOWL';

const DATA = { simulated: 'Simulated data', recorded: 'Nasdaq replay', live: undefined };

function paint(row: Element | undefined, bid: BookRow | undefined, ask: BookRow | undefined): void {
  if (!row) return;
  const [bidShares, bidBar, bidPrice, askPrice, askBar, askShares] = [...row.children];
  setText(bidShares, bid ? formatShares(bid.shares) : '');
  setText(bidPrice, bid ? formatPrice(bid.price) : '');
  setText(askPrice, ask ? formatPrice(ask.price) : '');
  setText(askShares, ask ? formatShares(ask.shares) : '');
  const size = (bar: Element | undefined, level: BookRow | undefined) => {
    const fill = bar?.firstElementChild;
    if (fill instanceof HTMLElement) {
      fill.style.width = `${((level?.fraction ?? 0) * 100).toFixed(1)}%`;
    }
  };
  size(bidBar, bid);
  size(askBar, ask);
}

export function LandingBook({ source }: { readonly source: MarketSource }) {
  const symbol = useMarket(source, (state) => state.symbol);
  const instruments = useMarket(source, (state) => state.instruments);
  const connection = useMarket(source, (state) => state.connection);
  const exchange = useMarket(source, (state) => state.exchange);
  const empty = useMarket(
    source,
    (state) => state.book.bids.length === 0 && state.book.asks.length === 0,
  );
  const stale = useMarket(source, isStale);
  const rows = useRef<HTMLDivElement>(null);
  const last = useRef<HTMLSpanElement>(null);

  useEffect(() => {
    if (symbol !== undefined) return;
    const chosen = instruments.find((i) => i.symbol === FAVOURITE) ?? instruments[0];
    if (chosen) source.select(chosen.symbol);
  }, [source, symbol, instruments]);

  const draw = useCallback((state: MarketState) => {
    const view = bookView(state.book, ROWS);
    ORDER.forEach((index) => {
      paint(rows.current?.children[index], view.bids[index], view.asks[index]);
    });
    setText(last.current, state.lastPrice === undefined ? MISSING : formatPrice(state.lastPrice));
  }, []);
  useFrame(source, draw);

  const shown = indicator(connection, exchange);
  const label = DATA[source.kind] ?? shown.text;
  const down = source.kind !== 'simulated' && (connection !== 'live' || stale);

  return (
    <section className="meet" aria-label="The order book of one stock">
      <div className="meet-head">
        <span className="symbol">{symbol ?? MISSING}</span>
        <span className="buy-text side">Buyers</span>
        <span ref={last} className="mid" aria-label="Last price" />
        <span className="sell-text side">Sellers</span>
        <span className="muted state" role="status">
          {label}
        </span>
      </div>
      {empty && (
        <p className="muted nothing">
          {down
            ? 'The market feed is not reachable right now. The page keeps trying.'
            : 'Waiting for orders…'}
        </p>
      )}
      <div
        ref={rows}
        className={`meet-rows${stale ? ' stale' : ''}`}
        role="table"
        aria-label="Shares wanted and offered at each price"
        hidden={empty}
      >
        {ORDER.map((index) => (
          <div key={index} className="meet-row" role="row">
            <span role="cell" className="muted" />
            <span className="bar buy" aria-hidden="true">
              <i />
            </span>
            <span role="cell" className="buy-text price" />
            <span role="cell" className="sell-text price" />
            <span className="bar sell" aria-hidden="true">
              <i />
            </span>
            <span role="cell" className="muted" />
          </div>
        ))}
      </div>
    </section>
  );
}
