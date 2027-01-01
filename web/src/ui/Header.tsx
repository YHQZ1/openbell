import { useCallback, useRef } from 'react';
import type { MarketSource, MarketState } from '../market/types';
import { formatChange, formatClock, formatDate, formatPrice } from '../view/format';
import { setText } from './dom';
import { useFrame, useMarket } from './useMarket';

interface Props {
  readonly source: MarketSource;
  readonly onPick: () => void;
}

export function Header({ source, onPick }: Props) {
  const symbol = useMarket(source, (state) => state.symbol);
  const instrument = source.instruments.find((i) => i.symbol === symbol);
  const price = useRef<HTMLSpanElement>(null);
  const change = useRef<HTMLSpanElement>(null);
  const clock = useRef<HTMLSpanElement>(null);

  const draw = useCallback(
    (state: MarketState) => {
      const shown = source.instruments.find((i) => i.symbol === state.symbol);
      if (!shown) return;
      setText(price.current, formatPrice(state.lastPrice));
      setText(change.current, formatChange(state.lastPrice, shown.previousClose));
      setText(clock.current, formatClock(state.time));
    },
    [source],
  );
  useFrame(source, draw);

  return (
    <header className="header">
      <h1>Openbell</h1>
      <button type="button" className="picker-button" onClick={onPick} aria-keyshortcuts="/">
        <strong>{symbol}</strong>
        <span className="muted">{instrument?.name}</span>
        <kbd>/</kbd>
      </button>
      <div className="quote">
        <span ref={price} className="last-price" aria-label="Last price" />
        <span ref={change} aria-label="Change since previous close" />
      </div>
      <div className="market-time">
        <span className="badge">Simulated data</span>
        <span className="muted">{formatDate(source.session.date)}</span>
        <span ref={clock} className="clock" aria-label="Market time" />
        <span className="muted">New York</span>
      </div>
    </header>
  );
}
