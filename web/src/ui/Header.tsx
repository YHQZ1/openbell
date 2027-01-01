import { useCallback, useRef } from 'react';
import type { MarketSource, MarketState } from '../market/types';
import { badge, dateText, indicator, nameText, quote, timeZone } from '../view/status';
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
  const exchange = useMarket(source, (state) => state.exchange);
  const served = source.kind !== 'simulated';
  const shown = indicator(connection, exchange);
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
      <h1 className="hidden">Market</h1>
      <button type="button" className="picker-button" onClick={onPick} aria-keyshortcuts="/">
        <strong>{symbol ?? 'Choose a stock'}</strong>
        <kbd>/</kbd>
      </button>
      <div className="quote">
        <span ref={price} className="last-price" aria-label="Last price" />
        <span ref={change} aria-label="Change since previous close" />
      </div>
      <span className="muted company">{name ?? nameText(source.kind, symbol)}</span>
      <div className="market-time">
        {served && (
          <span className={`connection ${shown.tone}`} role="status">
            {shown.text}
          </span>
        )}
        <span className="badge">{badge(source.kind)}</span>
        <span className={served ? 'date' : 'muted'}>{dateText(date)}</span>
        <span ref={clock} className="clock" aria-label="Market time" />
        <span className="muted zone">{timeZone(source.kind)}</span>
      </div>
    </header>
  );
}
