import { describe, expect, it } from 'vitest';
import { formatChange, formatClock, formatDate, formatPrice, formatShares } from './format';

describe('formatting', () => {
  it('shows cents, and four decimals only when the price needs them', () => {
    expect(formatPrice(241_300)).toBe('24.13');
    expect(formatPrice(241_305)).toBe('24.1305');
    expect(formatPrice(12_345_600)).toBe('1,234.56');
    expect(formatPrice(100)).toBe('0.01');
    expect(formatPrice(-500)).toBe('-0.05');
  });

  it('marks the direction of a change without relying on colour', () => {
    expect(formatChange(101_000, 100_000)).toBe('▲ +0.10 (1.00%)');
    expect(formatChange(99_000, 100_000)).toBe('▼ -0.10 (1.00%)');
    expect(formatChange(100_000, 100_000)).toBe('0.00 (0.00%)');
  });

  it('groups share counts, and formats market time and date', () => {
    expect(formatShares(12_500)).toBe('12,500');
    expect(formatClock(34_200_999)).toBe('09:30:00');
    expect(formatClock(57_600_000, false)).toBe('16:00');
    expect(formatDate('2027-01-04')).toBe('Mon, 4 Jan 2027');
  });
});
