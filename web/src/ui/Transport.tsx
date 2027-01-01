import { useCallback, useRef } from 'react';
import { SPEEDS, type Day, type MarketSource, type MarketState } from '../market/types';
import { dayFraction } from '../view/book';
import { formatClock } from '../view/format';
import { isOver, MISSING, notice } from '../view/status';
import { useFrame, useMarket } from './useMarket';

export function Transport({ source }: { readonly source: MarketSource }) {
  const message = useMarket(source, (state) => notice(state, source.kind));

  return (
    <footer className="transport">
      {source.day === undefined ? (
        <span className="muted">A live market: there is nothing to pause or replay.</span>
      ) : (
        <Controls source={source} />
      )}
      <span className="notice" role="status">
        {message}
      </span>
      {source.day !== undefined && <Timeline source={source} day={source.day} />}
    </footer>
  );
}

function Controls({ source }: { readonly source: MarketSource }) {
  const paused = useMarket(source, (state) => state.paused);
  const speed = useMarket(source, (state) => state.speed);
  const over = useMarket(source, (state) => isOver(state.status));
  const live = useMarket(source, (state) => state.connection === 'live');

  return (
    <>
      <button
        type="button"
        className="play"
        aria-keyshortcuts="Space"
        disabled={!live}
        onClick={() => {
          if (over) source.restart();
          else source.setPaused(!paused);
        }}
      >
        {over ? 'Replay day' : paused ? '▶ Play' : '❚❚ Pause'}
      </button>
      {source.kind === 'recorded' && (
        <button type="button" disabled={!live || over} onClick={source.restart}>
          Restart
        </button>
      )}
      <div className="speeds" role="group" aria-label="Speed">
        {SPEEDS.map((choice) => (
          <button
            key={choice}
            type="button"
            aria-pressed={speed === choice}
            disabled={!live}
            onClick={() => {
              source.setSpeed(choice);
            }}
          >
            {choice}×
          </button>
        ))}
      </div>
    </>
  );
}

function Timeline({ source, day }: { readonly source: MarketSource; readonly day: Day }) {
  const timeline = useRef<HTMLDivElement>(null);
  const { start, end } = day;

  const draw = useCallback(
    (state: MarketState) => {
      const element = timeline.current;
      if (!element) return;
      const fraction = state.time === undefined ? 0 : dayFraction(state.time, day);
      element.style.setProperty('--done', fraction.toFixed(5));
      element.setAttribute('aria-valuenow', String(Math.round(fraction * 100)));
      element.setAttribute(
        'aria-valuetext',
        state.time === undefined ? MISSING : formatClock(state.time),
      );
    },
    [day],
  );
  useFrame(source, draw);

  return (
    <div className="day">
      <span className="muted">{formatClock(start, false)}</span>
      <div
        ref={timeline}
        className="timeline"
        role="progressbar"
        aria-label="Position in the day"
        aria-valuemin={0}
        aria-valuemax={100}
      />
      <span className="muted">{formatClock(end, false)}</span>
    </div>
  );
}
