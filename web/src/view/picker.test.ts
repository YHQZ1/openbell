import { describe, expect, it } from 'vitest';
import { matching, moveHighlight } from './picker';

const instruments = [
  { symbol: 'KETL', name: 'Lumen Kettle', previousClose: 1 },
  { symbol: 'LUMA', name: 'Luma Works', previousClose: 1 },
];

describe('picker', () => {
  it('puts symbol matches before name matches', () => {
    expect(matching(instruments, ' lu ').map((i) => i.symbol)).toEqual(['LUMA', 'KETL']);
    expect(matching(instruments, '')).toEqual(instruments);
    expect(matching(instruments, 'zz')).toEqual([]);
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
