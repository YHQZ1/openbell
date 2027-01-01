import { describe, expect, it } from 'vitest';
import { Ring } from '../market/ring';
import { DEPTH, type Sample } from '../market/types';
import {
  columns,
  FULL_SHARES,
  heatStep,
  priceLabels,
  priceRange,
  priceToY,
  rowCount,
  sharesAt,
  timeLabels,
  tradeRadius,
  yToPrice,
} from './chart';

function sample(time: number, bid = 10_000, ask = 10_200): Sample {
  const bidShares = new Int32Array(DEPTH);
  const askShares = new Int32Array(DEPTH);
  bidShares[0] = 700;
  bidShares[2] = 300;
  askShares[1] = 500;
  return { time, bid, ask, last: bid, bought: 100, sold: 10, bidShares, askShares };
}

function history(count: number, capacity = 1000): Ring<Sample> {
  const ring = new Ring<Sample>(capacity);
  for (let index = 0; index < count; index += 1) ring.push(sample(index * 500));
  return ring;
}

describe('columns', () => {
  it('shows one sample per column at 1x, newest last', () => {
    expect(columns(history(10), 1, 3).map((c) => c.time)).toEqual([3500, 4000, 4500]);
  });

  it('merges samples at higher speeds and adds up their volume', () => {
    const merged = columns(history(10), 10, 5);
    expect(merged.map((c) => c.time)).toEqual([1500, 3500, 4500]);
    expect(merged.map((c) => c.bought)).toEqual([400, 400, 200]);
  });

  it('keeps finished columns unchanged when new samples arrive', () => {
    const before = columns(history(12), 10, 5).slice(0, 2);
    expect(columns(history(15), 10, 5).slice(0, 2)).toEqual(before);
  });

  it('reads only what the history still holds', () => {
    expect(columns(history(10, 4), 1, 100)).toHaveLength(4);
    expect(columns(history(0), 1, 100)).toEqual([]);
  });
});

describe('price scale', () => {
  const range = { low: 10_000, high: 11_000 };

  it('covers every quote with a margin, on round prices', () => {
    expect(priceRange([sample(0, 23_400, 23_600)])).toEqual({ low: 22_000, high: 25_000 });
    expect(priceRange([])).toEqual({ low: 0, high: 1000 });
  });

  it('maps prices to rows and back', () => {
    expect(rowCount(range)).toBe(11);
    expect(priceToY(11_000, range, 110)).toBe(5);
    expect(priceToY(10_000, range, 110)).toBe(105);
    expect(yToPrice(5, range, 110)).toBe(11_000);
    expect(yToPrice(109, range, 110)).toBe(10_000);
  });

  it('labels round prices that fit the height', () => {
    expect(priceLabels(range, 100)).toEqual([10_000, 10_500, 11_000]);
  });
});

describe('depth', () => {
  it('reads the shares waiting at a price in one column', () => {
    const at = sample(0);
    expect(sharesAt(at, 10_000)).toEqual({ side: 'buy', shares: 700 });
    expect(sharesAt(at, 9800)).toEqual({ side: 'buy', shares: 300 });
    expect(sharesAt(at, 10_300)).toEqual({ side: 'sell', shares: 500 });
    expect(sharesAt(at, 10_100)).toEqual({ side: 'sell', shares: 0 });
    expect(sharesAt(at, 100)).toEqual({ side: 'buy', shares: 0 });
  });

  it('gets brighter with more shares and stops at the top', () => {
    expect(heatStep(0, 64)).toBe(0);
    expect(heatStep(1, 64)).toBe(1);
    expect(heatStep(1000, 64)).toBeLessThan(heatStep(5000, 64));
    expect(heatStep(FULL_SHARES * 5, 64)).toBe(63);
  });

  it('marks only unusually large volume for the time a column covers', () => {
    expect(tradeRadius(500, 1)).toBe(0);
    expect(tradeRadius(900, 1)).toBeGreaterThan(0);
    expect(tradeRadius(900, 100)).toBe(0);
    expect(tradeRadius(1_000_000, 1)).toBe(5);
  });
});

describe('time labels', () => {
  it('labels round times spaced far enough apart', () => {
    const samples = Array.from({ length: 100 }, (_, index) => sample(10_000 + index * 500));
    expect(timeLabels(samples, 3)).toEqual([{ column: 40, time: 30_000 }]);
    expect(timeLabels(samples.slice(0, 1), 3)).toEqual([]);
  });
});
