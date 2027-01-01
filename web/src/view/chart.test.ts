import { describe, expect, it } from 'vitest';
import { Ring } from '../market/ring';
import { ladder } from '../market/ladder';
import type { Sample } from '../market/types';
import {
  columns,
  depthRows,
  FULL_SHARES,
  MOST_ROWS,
  heatStep,
  priceLabels,
  priceRange,
  priceToY,
  rowCount,
  sharesAt,
  tickAt,
  timeLabels,
  tradeRadius,
  yToPrice,
} from './chart';

function sample(time: number, bid = 10_000, ask = 10_200): Sample {
  return {
    time,
    bids: ladder([
      { price: bid, shares: 700 },
      { price: bid - 200, shares: 300 },
    ]),
    asks: ladder([{ price: ask + 100, shares: 500 }]),
    last: bid,
    bought: 100,
    sold: 10,
    hidden: 1,
  };
}

function quote(last: number | undefined, bid?: number, ask?: number): Sample {
  const side = (price: number | undefined) =>
    ladder(price === undefined ? [] : [{ price, shares: 100 }]);
  return { time: 0, bids: side(bid), asks: side(ask), last, bought: 0, sold: 0, hidden: 0 };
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
    expect(merged.map((c) => c.sold)).toEqual([40, 40, 20]);
    expect(merged.map((c) => c.hidden)).toEqual([4, 4, 2]);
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
  const range = { low: 10_000, high: 11_000, step: 100 };

  it('covers every quote with a margin, on round prices', () => {
    expect(priceRange([sample(0, 23_400, 23_500)])).toEqual({
      low: 21_000,
      high: 25_000,
      step: 100,
    });
    expect(priceRange([])).toEqual({ low: 0, high: 1000, step: 100 });
  });

  it('uses hundredths of a cent below a dollar and never goes below zero', () => {
    expect([tickAt(9_999), tickAt(10_000)]).toEqual([1, 100]);
    expect(priceRange([quote(12, 11, 13)])).toEqual({ low: 0, high: 30, step: 1 });
  });

  it('keeps the rows few when the prices are far apart', () => {
    for (const [bid, ask] of [
      [100, 1_999_990_000],
      [1, 4_000_000_000],
      [500_000, 900_000],
    ] as const) {
      const wide = priceRange([quote(undefined, bid, ask)]);
      expect(rowCount(wide)).toBeLessThanOrEqual(MOST_ROWS);
      expect(Number.isInteger(wide.step)).toBe(true);
      expect(wide.low).toBeLessThanOrEqual(bid);
      expect(wide.high).toBeGreaterThanOrEqual(ask);
    }
  });

  it('leaves quotes far from the last trade off the chart', () => {
    const stub = priceRange([quote(2_000_000, 1_999_900, 1_999_990_000)]);
    expect(stub.high).toBeLessThan(2_100_000);
    expect(stub.step).toBe(100);
    expect(priceRange([quote(2_000_000, 100, 2_000_100)]).low).toBeGreaterThan(1_900_000);
    expect(priceRange([quote(2_000_000, 1_950_000, 2_050_000)]).low).toBeLessThanOrEqual(1_950_000);
  });

  it('covers the nearest levels of each side, and no deeper than that', () => {
    const at = (prices: number[]) => ladder(prices.map((price) => ({ price, shares: 1 })));
    const deep = {
      ...quote(1_600),
      bids: at([1_590, 1_580, 1_570, 1_560, 1_550, 1_540, 1_530, 1_520, 1_501]),
      asks: at([1_610, 1_620, 1_630, 1_640, 1_650, 1_660, 1_670, 1_690, 1_699]),
    };
    expect(priceRange([deep])).toEqual({ low: 1_480, high: 1_720, step: 2 });
  });

  it('covers every price that traded, however far it moved', () => {
    const moved = priceRange([quote(1_000_000), quote(3_000_000)]);
    expect(moved.low).toBeLessThanOrEqual(1_000_000);
    expect(moved.high).toBeGreaterThanOrEqual(3_000_000);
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
    expect(priceLabels({ low: 0, high: 2_000_000_000, step: 20_000_000 }, 200)).toEqual([
      0, 500_000_000, 1_000_000_000, 1_500_000_000, 2_000_000_000,
    ]);
    expect(priceLabels({ low: 0, high: 30, step: 1 }, 200).every(Number.isInteger)).toBe(true);
  });
});

describe('depth', () => {
  it('reads the shares waiting at a price in one column', () => {
    const at = sample(0);
    const range = { low: 9_000, high: 11_000, step: 100 };
    expect(sharesAt(at, range, 10_000)).toEqual({ buy: 700, sell: 0 });
    expect(sharesAt(at, range, 9800)).toEqual({ buy: 300, sell: 0 });
    expect(sharesAt(at, range, 10_300)).toEqual({ buy: 0, sell: 500 });
    expect(sharesAt(at, range, 10_100)).toEqual({ buy: 0, sell: 0 });
  });

  it('adds up every level that falls in one row, and drops those off the chart', () => {
    const at = sample(0);
    const coarse = { low: 10_000, high: 12_000, step: 1_000 };
    expect([...depthRows(at, coarse, 'buy')]).toEqual([[2, 700]]);
    expect([...depthRows(at, { low: 9_000, high: 11_000, step: 1_000 }, 'buy')]).toEqual([
      [1, 700],
      [2, 300],
    ]);
    expect([...depthRows(at, { low: 0, high: 5_000, step: 1_000 }, 'sell')]).toEqual([]);
    expect([...depthRows(at, { low: 9_000, high: 11_000, step: 500 }, 'sell')]).toEqual([[2, 500]]);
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
