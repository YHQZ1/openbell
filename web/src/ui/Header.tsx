import { useCallback, useRef } from 'react';
import type { MarketSource, MarketState } from '../market/types';
import { badge, connectionText, dateText, quote } from '../view/status';
import { setText } from './dom';
import { useFrame, useMarket } from './useMarket';

interface Props {
  readonly source: MarketSource;
  readonly onPick: () => void;
}

export function Header({ source, onPick }: Props) {
  const symbol = useMarket(source, (state) => state.symbol);
  const name = useMarket(
    source,
    (state) => state.instruments.find((i) => i.symbol === state.symbol)?.name,
  );
  const date = useMarket(source, (state) => state.date);
  const connection = useMarket(source, (state) => state.connection);
  const recorded = source.kind === 'recorded';
  const price = useRef<HTMLSpanElement>(null);
  const change = useRef<HTMLSpanElement>(null);
  const clock = useRef<HTMLSpanElement>(null);

  const draw = useCallback((state: MarketState) => {
    const shown = quote(state);
    setText(price.current, shown.price);
    setText(change.current, shown.change);
    change.current?.classList.toggle('muted', !shown.known);
    setText(clock.current, shown.clock);
  }, []);
  useFrame(source, draw);

  return (
    <header className="header">
      <h1>Openbell</h1>
      <button type="button" className="picker-button" onClick={onPick} aria-keyshortcuts="/">
        <strong>{symbol ?? 'Choose a stock'}</strong>
        <span className="muted">{name ?? (symbol === undefined ? '' : 'no name in file')}</span>
        <kbd>/</kbd>
      </button>
      <div className="quote">
        <span ref={price} className="last-price" aria-label="Last price" />
        <span ref={change} aria-label="Change since previous close" />
      </div>
      <div className="market-time">
        {recorded && (
          <span className={`connection ${connection}`}>{connectionText(connection)}</span>
        )}
        <span className="badge">{badge(source.kind)}</span>
        <span className={recorded ? 'date' : 'muted'}>{dateText(date)}</span>
        <span ref={clock} className="clock" aria-label="Market time" />
        <span className="muted">New York</span>
      </div>
    </header>
  );
}
