import { describe, expect, it } from 'vitest';
import { bookView, dayFraction } from './book';

describe('book view', () => {
  it('sizes bars against the largest visible level and finds the spread', () => {
    const view = bookView(
      {
        bids: [
          { price: 1000, shares: 200 },
          { price: 900, shares: 400 },
          { price: 800, shares: 9000 },
        ],
        asks: [{ price: 1200, shares: 100 }],
      },
      2,
    );
    expect(view.bids.map((row) => row.fraction)).toEqual([0.5, 1]);
    expect(view.asks.map((row) => row.fraction)).toEqual([0.25]);
    expect(view.spread).toBe(200);
  });

  it('has no spread when a side is empty', () => {
    const level = [{ price: 5, shares: 1 }];
    expect(bookView({ bids: [], asks: [] }, 5).spread).toBeUndefined();
    expect(bookView({ bids: level, asks: [] }, 5).spread).toBeUndefined();
    expect(bookView({ bids: [], asks: level }, 5).spread).toBeUndefined();
  });

  it('places a time within the day', () => {
    const day = { start: 100, end: 200 };
    expect([50, 150, 250].map((time) => dayFraction(time, day))).toEqual([0, 0.5, 1]);
  });
});
