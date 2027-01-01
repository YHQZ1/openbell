import { describe, expect, it } from 'vitest';
import { newClickId } from './click';

describe('a click id', () => {
  it('is 14 letters and digits, different every time', () => {
    const ids = Array.from({ length: 200 }, () => newClickId());
    for (const id of ids) expect(id).toMatch(/^[0-9A-Za-z]{14}$/);
    expect(new Set(ids).size).toBe(200);
  });

  it('throws away the bytes that would favour some letters', () => {
    let calls = 0;
    const id = newClickId((bytes) => {
      bytes.fill(calls === 0 ? 248 : 61);
      calls += 1;
    });
    expect(id).toBe('z'.repeat(14));
    expect(calls).toBe(2);
  });
});
