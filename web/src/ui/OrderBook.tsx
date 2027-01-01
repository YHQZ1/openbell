import { useCallback, useRef } from 'react';
import type { MarketSource, MarketState, Side } from '../market/types';
import { bookView, type BookRow } from '../view/book';
import { formatPrice, formatShares } from '../view/format';
import { MISSING } from '../view/status';
import { setText } from './dom';
import { useFrame } from './useMarket';

const ROWS = 20;
const ORDER = Array.from({ length: ROWS }, (_, index) => index);

function paint(row: HTMLElement | null | undefined, level: BookRow | undefined) {
  if (!row) return;
  row.style.visibility = level ? 'visible' : 'hidden';
  if (!level) return;
  row.style.setProperty('--fill', level.fraction.toFixed(3));
  setText(row.children[0], formatPrice(level.price));
  setText(row.children[1], formatShares(level.shares));
}

export function OrderBook({ source }: { readonly source: MarketSource }) {
  const asks = useRef<HTMLDivElement>(null);
  const bids = useRef<HTMLDivElement>(null);
  const spread = useRef<HTMLSpanElement>(null);

  const draw = useCallback((state: MarketState) => {
    const view = bookView(state.book, ROWS);
    ORDER.forEach((index) => {
      paint(asks.current?.children[index] as HTMLElement | undefined, view.asks[index]);
      paint(bids.current?.children[index] as HTMLElement | undefined, view.bids[index]);
    });
    setText(spread.current, view.spread === undefined ? MISSING : formatPrice(view.spread));
  }, []);
  useFrame(source, draw);

  const rows = (side: Side) =>
    ORDER.map((index) => (
      <div key={index} className={`row level ${side}`} role="row">
        <span role="cell" />
        <span role="cell" />
      </div>
    ));

  return (
    <section className="panel book" aria-labelledby="book-title">
      <h2 id="book-title">Order book</h2>
      <div className="row columns">
        <span>Price</span>
        <span>Shares</span>
      </div>
      <div ref={asks} className="asks" role="table" aria-label="Asks, sellers waiting">
        {rows('sell')}
      </div>
      <div className="spread">
        <span>
          <span className="sell-text">▲ asks</span> <span className="buy-text">▼ bids</span>
        </span>
        <span>
          Spread <span ref={spread} />
        </span>
      </div>
      <div ref={bids} className="bids" role="table" aria-label="Bids, buyers waiting">
        {rows('buy')}
      </div>
    </section>
  );
}
