import { describe, expect, it } from 'vitest';
import { buyLimit, HIGHEST_PRICE, parsePrice, parseShares, sellLimit } from './money';

const value = (parsed: ReturnType<typeof parsePrice>) => (parsed.ok ? parsed.value : parsed.why);

describe('typed shares', () => {
  it.each([
    ['30', 30],
    [' 7 ', 7],
    ['999999', 999_999],
    ['007', 7],
  ])('reads %j', (text, shares) => {
    expect(parseShares(text)).toEqual({ ok: true, value: shares });
  });

  it.each(['', '0', '-1', '+1', '1.5', '1,000', '1e3', '0x10', '30 shares', '1000000'])(
    'refuses %j',
    (text) => {
      expect(parseShares(text).ok).toBe(false);
    },
  );
});

describe('typed prices', () => {
  it.each([
    ['86.40', 864_000],
    ['86.4', 864_000],
    ['86', 860_000],
    ['86.', 860_000],
    ['0.5', 5_000],
    ['.0001', 1],
    ['0.9999', 9_999],
    ['1.00', 10_000],
    ['1.01', 10_100],
    ['199999.99', HIGHEST_PRICE],
  ])('reads %j without losing a digit', (text, units) => {
    expect(value(parsePrice(text))).toBe(units);
  });

  it.each([
    '',
    '.',
    '0',
    '0.0000',
    '-5',
    '1,000',
    '$5',
    '5e2',
    '1.00001',
    '1.005',
    '86.401',
    '200000',
    '199999.9999',
    'NaN',
    'Infinity',
  ])('refuses %j', (text) => {
    expect(parsePrice(text).ok).toBe(false);
  });

  it('says why a price between two cents is refused', () => {
    expect(value(parsePrice('86.401'))).toBe('From $1.00 up, a price is in whole cents.');
  });
});

describe('the price limit of a buy-now order', () => {
  it.each([
    [864_200, 907_400],
    [2_000_100, 2_100_100],
    [10_000, 10_500],
    [9_523, 9_999],
    [9_524, 10_000],
    [9_600, 10_000],
    [9_700, 10_100],
    [1, 1],
    [HIGHEST_PRICE, HIGHEST_PRICE],
  ])('is 5%% above an ask of %i, rounded down to a tick', (ask, limit) => {
    expect(buyLimit(ask)).toBe(limit);
  });

  it.each([
    [863_900, 820_800],
    [2_000_100, 1_900_100],
    [10_000, 9_500],
    [10_500, 9_975],
    [10_600, 10_100],
    [1, 1],
    [HIGHEST_PRICE, 1_900_000_000],
  ])('and for a sell, 5%% below a bid of %i, rounded up', (bid, limit) => {
    expect(sellLimit(bid)).toBe(limit);
  });
});

describe('the same cases the web service is tested with', () => {
  it('rounds buys down', () => {
    expect([2_000_200, 1_000_000, 10_000, 9_999, 5_000, 19, 1].map(buyLimit)).toEqual([
      2_100_200, 1_050_000, 10_500, 10_400, 5_250, 19, 1,
    ]);
  });

  it('rounds sells up', () => {
    expect([990_000, 2_000_200, 10_500, 10_600, 5_000, 1].map(sellLimit)).toEqual([
      940_500, 1_900_200, 9_975, 10_100, 4_750, 1,
    ]);
  });
});
