import { describe, expect, it } from 'vitest';
import { ladder, levelsOf } from './ladder';

describe('ladder', () => {
  it('packs levels, keeping large prices and capping impossible share counts', () => {
    const levels = [
      { price: 3_000_000_000, shares: 5 },
      { price: 1, shares: 2 ** 40 },
    ];
    expect(levelsOf(ladder(levels))).toEqual([
      { price: 3_000_000_000, shares: 5 },
      { price: 1, shares: 4_294_967_295 },
    ]);
    expect(levelsOf(ladder([]))).toEqual([]);
  });
});
