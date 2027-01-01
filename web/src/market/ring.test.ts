import { describe, expect, it } from 'vitest';
import { Ring } from './ring';

describe('Ring', () => {
  it('keeps the newest items under their absolute index', () => {
    const ring = new Ring<string>(3);
    for (const item of ['a', 'b', 'c', 'd', 'e']) ring.push(item);
    expect([ring.first, ring.end]).toEqual([2, 5]);
    expect([ring.at(1), ring.at(2), ring.at(4), ring.at(5)]).toEqual([
      undefined,
      'c',
      'e',
      undefined,
    ]);
  });
});
