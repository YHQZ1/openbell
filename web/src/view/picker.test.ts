import { describe, expect, it } from 'vitest';
import { matching, moveHighlight } from './picker';

const instruments = [
  { symbol: 'KETL', name: 'Lumen Kettle', previousClose: 1 },
  { symbol: 'LUMA', name: 'Luma Works', previousClose: 1 },
];

const symbols = (query: string, limit = 10) =>
  matching(instruments, query, limit).shown.map((i) => i.symbol);

describe('picker', () => {
  it('puts symbol matches before name matches', () => {
    expect(symbols(' lu ')).toEqual(['LUMA', 'KETL']);
    expect(symbols('')).toEqual(['KETL', 'LUMA']);
    expect(matching(instruments, 'zz', 10)).toEqual({ shown: [], total: 0 });
  });

  it('shows only so many of thousands, and says how many there are', () => {
    const many = Array.from({ length: 9000 }, (_, index) => ({ symbol: `S${String(index)}` }));
    const found = matching(many, 's', 50);
    expect(found.shown).toHaveLength(50);
    expect(found.total).toBe(9000);
    expect(symbols('lu', 1)).toEqual(['LUMA']);
    expect(symbols('', 1)).toEqual(['KETL']);
  });

  it('finds a stock that has no name by its symbol only', () => {
    expect(matching([{ symbol: 'AAPL' }], 'aa', 10).total).toBe(1);
    expect(matching([{ symbol: 'AAPL' }], 'apple', 10).total).toBe(0);
  });

  it('moves the highlight and wraps round', () => {
    expect(moveHighlight(1, 'ArrowDown', 2)).toBe(0);
    expect(moveHighlight(0, 'ArrowUp', 2)).toBe(1);
    expect(moveHighlight(1, 'Home', 2)).toBe(0);
    expect(moveHighlight(0, 'End', 2)).toBe(1);
    expect(moveHighlight(1, 'a', 2)).toBe(1);
    expect(moveHighlight(1, 'ArrowDown', 0)).toBe(0);
  });
});
