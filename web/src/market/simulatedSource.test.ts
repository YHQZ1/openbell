import { describe, expect, it, vi } from 'vitest';
import {
  createSimulatedSource,
  MAX_FRAME_MS,
  SESSION,
  START_TIME,
  type SimulatedSource,
} from './simulatedSource';
import { levelsOf } from './ladder';
import { TICK } from './simulatedBook';
import { DEPTH, SAMPLE_MS, type Level, type MarketState } from './types';

const idle = () => () => undefined;

function run(source: SimulatedSource, frames: number, frameMs = MAX_FRAME_MS) {
  for (let frame = 0; frame < frames; frame += 1) source.advance(frameMs);
}

function snapshot(state: MarketState) {
  return {
    time: state.time,
    book: state.book,
    trades: state.trades,
    last: state.history.at(state.history.end - 1),
  };
}

function problems(levels: readonly Level[], direction: 1 | -1): string[] {
  return levels.flatMap((level, index) => {
    const before = levels[index - 1];
    const found: string[] = [];
    if (!Number.isInteger(level.shares) || level.shares <= 0) found.push('size');
    if (!Number.isInteger(level.price) || level.price % TICK !== 0) found.push('price');
    if (before && (level.price - before.price) * direction <= 0) found.push('order');
    return found;
  });
}

describe('simulated source', () => {
  it('starts mid-morning with history behind it', () => {
    const source = createSimulatedSource(1, idle);
    const state = source.read();
    expect(source.day).toEqual({ start: SESSION.open, end: SESSION.close });
    expect([source.kind, state.connection, state.date]).toEqual([
      'simulated',
      'live',
      SESSION.date,
    ]);
    expect(state.time).toBe(START_TIME);
    expect(state.history.end).toBe((START_TIME - SESSION.open) / SAMPLE_MS);
    expect(state.trades.length).toBeGreaterThan(0);
  });

  it('gives the same market for the same seed and another for another seed', () => {
    const [a, b, other] = [7, 7, 8].map((seed) => {
      const source = createSimulatedSource(seed, idle);
      run(source, 50);
      return snapshot(source.read());
    });
    expect(a).toEqual(b);
    expect(a).not.toEqual(other);
  });

  it('gives the same market whatever the speed and frame length', () => {
    const slow = createSimulatedSource(3, idle);
    run(slow, 1000, 10);
    const fast = createSimulatedSource(3, idle);
    fast.setSpeed(10);
    run(fast, 10, 100);
    expect(snapshot(fast.read())).toEqual(snapshot(slow.read()));
  });

  it('never crosses the book or holds a negative size', () => {
    const source = createSimulatedSource(11, idle);
    source.setSpeed(100);
    const found: string[] = [];
    for (const instrument of source.read().instruments) {
      source.select(instrument.symbol);
      for (let frame = 0; frame < 100; frame += 1) {
        run(source, 1);
        const { bids, asks } = source.read().book;
        found.push(...problems(bids, -1), ...problems(asks, 1));
        if (!bids[0] || !asks[0] || bids[0].price >= asks[0].price) found.push('crossed');
      }
      const { history } = source.read();
      for (let index = history.first; index < history.end; index += 1) {
        const sample = history.at(index);
        if (!sample) {
          found.push('missing sample');
          continue;
        }
        const bids = levelsOf(sample.bids);
        const asks = levelsOf(sample.asks);
        if (Math.min(bids.length, asks.length) < 20) found.push('shallow sample');
        if (Math.max(bids.length, asks.length) > DEPTH) found.push('deep sample');
        found.push(...problems(bids, -1), ...problems(asks, 1));
        if ((bids[0]?.price ?? 0) >= (asks[0]?.price ?? 0)) found.push('crossed sample');
      }
    }
    expect(found).toEqual([]);
  });

  it('takes traded shares off the book and counts them by side', () => {
    const source = createSimulatedSource(5, idle);
    const found: string[] = [];
    let traded = 0;
    for (let period = 0; period < 400; period += 1) {
      run(source, SAMPLE_MS / MAX_FRAME_MS);
      const { history, trades, time } = source.read();
      const recent = trades.filter((trade) => trade.time > (time ?? 0) - SAMPLE_MS);
      const total = (taker: 'buy' | 'sell') =>
        recent.filter((t) => t.taker === taker).reduce((sum, t) => sum + t.shares, 0);
      const sample = history.at(history.end - 1);
      if (sample?.time !== time) found.push('time');
      if (sample?.bought !== total('buy') || sample.sold !== total('sell')) found.push('volume');
      const fills = new Set(recent.map((trade) => `${String(trade.time)} ${String(trade.price)}`));
      if (fills.size !== recent.length) found.push('filled one price twice');
      traded += recent.length;
    }
    expect(found).toEqual([]);
    expect(traded).toBeGreaterThan(100);
  });

  it('does not move while paused', () => {
    const source = createSimulatedSource(1, idle);
    source.setPaused(true);
    run(source, 50);
    expect(source.read().time).toBe(START_TIME);
  });

  it('does not jump ahead after a long gap between frames', () => {
    const source = createSimulatedSource(1, idle);
    source.setSpeed(100);
    source.advance(60_000);
    expect(source.read().time).toBe(START_TIME + MAX_FRAME_MS * 100);
  });

  it('stops at the close and can replay the day', () => {
    const source = createSimulatedSource(1, idle);
    source.setSpeed(100);
    run(source, (SESSION.close - START_TIME) / (MAX_FRAME_MS * 100) + 10);
    expect(source.read().time).toBe(SESSION.close);
    expect(source.read().status).toBe('finished');
    source.restart();
    expect(source.read().time).toBe(START_TIME);
    expect(source.read().status).toBe('playing');
  });

  it('tells listeners once per frame that changed something', () => {
    const source = createSimulatedSource(1, idle);
    const listener = vi.fn();
    source.subscribe(listener);
    source.advance(10);
    expect(listener).toHaveBeenCalledTimes(0);
    source.setSpeed(100);
    listener.mockClear();
    source.advance(100);
    expect(listener).toHaveBeenCalledTimes(1);
  });

  it('runs frames only while someone is listening', () => {
    const stop = vi.fn();
    const schedule = vi.fn(() => stop);
    const source = createSimulatedSource(1, schedule);
    const first = source.subscribe(() => undefined);
    const second = source.subscribe(() => undefined);
    expect(schedule).toHaveBeenCalledTimes(1);
    first();
    expect(stop).not.toHaveBeenCalled();
    second();
    expect(stop).toHaveBeenCalledTimes(1);
  });

  it('refuses a symbol it does not have', () => {
    const source = createSimulatedSource(1, idle);
    expect(() => {
      source.select('NOPE');
    }).toThrow('unknown symbol');
  });
});
