import { useCallback, useRef } from 'react';
import { SHOWN_TRADES, type MarketSource, type MarketState } from '../market/types';
import { formatClock, formatPrice, formatShares } from '../view/format';
import { takerMark } from '../view/trade';
import { setText } from './dom';
import { useFrame } from './useMarket';

const ROWS = Array.from({ length: SHOWN_TRADES }, (_, index) => index);

export function Trades({ source }: { readonly source: MarketSource }) {
  const list = useRef<HTMLDivElement>(null);

  const draw = useCallback((state: MarketState) => {
    ROWS.forEach((index) => {
      const row = list.current?.children[index] as HTMLElement | undefined;
      if (!row) return;
      const trade = state.trades[index];
      row.style.visibility = trade ? 'visible' : 'hidden';
      if (!trade) return;
      row.className = `row trade ${trade.taker ?? 'unknown'}`;
      setText(row.children[0], formatClock(trade.time));
      setText(row.children[1], `${takerMark(trade.taker)} ${formatPrice(trade.price)}`);
      setText(row.children[2], formatShares(trade.shares));
    });
  }, []);
  useFrame(source, draw);

  return (
    <section className="panel trades" aria-labelledby="trades-title">
      <h2 id="trades-title">Trades</h2>
      <div className="row trade columns">
        <span>Time</span>
        <span>Price</span>
        <span>Shares</span>
      </div>
      <div ref={list} className="trade-list" role="table" aria-label="Recent trades, newest first">
        {ROWS.map((index) => (
          <div key={index} className="row trade" role="row">
            <span role="cell" />
            <span role="cell" />
            <span role="cell" />
          </div>
        ))}
      </div>
      <p className="note muted">
        ▲ a buyer took the offer · ▼ a seller hit the bid
        {source.kind === 'recorded' && ' · ◆ hidden order, side unknown'}
      </p>
    </section>
  );
}
