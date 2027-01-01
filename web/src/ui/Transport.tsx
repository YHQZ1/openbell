import { useCallback, useRef } from 'react';
import { SPEEDS, type MarketSource, type MarketState } from '../market/types';
import { dayFraction } from '../view/book';
import { formatClock } from '../view/format';
import { useFrame, useMarket } from './useMarket';

export function Transport({ source }: { readonly source: MarketSource }) {
  const paused = useMarket(source, (state) => state.paused);
  const speed = useMarket(source, (state) => state.speed);
  const ended = useMarket(source, (state) => state.time >= source.session.close);
  const timeline = useRef<HTMLDivElement>(null);
  const { open, close } = source.session;

  const draw = useCallback(
    (state: MarketState) => {
      const element = timeline.current;
      if (!element) return;
      const fraction = dayFraction(state.time, source.session);
      element.style.setProperty('--done', fraction.toFixed(5));
      element.setAttribute('aria-valuenow', String(Math.round(fraction * 100)));
      element.setAttribute('aria-valuetext', formatClock(state.time));
    },
    [source],
  );
  useFrame(source, draw);

  return (
    <footer className="transport">
      <button
        type="button"
        className="play"
        aria-keyshortcuts="Space"
        onClick={() => {
          if (ended) source.restart();
          else source.setPaused(!paused);
        }}
      >
        {ended ? 'Replay day' : paused ? '▶ Play' : '❚❚ Pause'}
      </button>
      <div className="speeds" role="group" aria-label="Speed">
        {SPEEDS.map((choice) => (
          <button
            key={choice}
            type="button"
            aria-pressed={speed === choice}
            onClick={() => {
              source.setSpeed(choice);
            }}
          >
            {choice}×
          </button>
        ))}
      </div>
      <div className="day">
        <span className="muted">{formatClock(open, false)}</span>
        <div
          ref={timeline}
          className="timeline"
          role="progressbar"
          aria-label="Position in the trading day"
          aria-valuemin={0}
          aria-valuemax={100}
        />
        <span className="muted">{formatClock(close, false)}</span>
      </div>
    </footer>
  );
}
