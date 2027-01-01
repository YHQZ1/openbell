export const MOST_SHARES = 999_999;
export const HIGHEST_PRICE = 1_999_999_900;
export const ONE_DOLLAR = 10_000;
export const ONE_CENT = 100;

export type Parsed =
  { readonly ok: true; readonly value: number } | { readonly ok: false; readonly why: string };

const no = (why: string): Parsed => ({ ok: false, why });

export function parseShares(text: string): Parsed {
  const trimmed = text.trim();
  if (trimmed === '') return no('Enter how many shares.');
  if (!/^\d+$/.test(trimmed)) return no('Shares are a whole number, with no commas or signs.');
  const value = Number(trimmed);
  if (value === 0) return no('An order is for at least one share.');
  if (value > MOST_SHARES) return no('An order can be at most 999,999 shares.');
  return { ok: true, value };
}

export function parsePrice(text: string): Parsed {
  const trimmed = text.trim();
  if (trimmed === '') return no('Enter a price.');
  const found = /^(\d*)(?:\.(\d{0,4}))?$/.exec(trimmed);
  const dollars = found?.[1] ?? '';
  const fraction = found?.[2] ?? '';
  if (!found || dollars + fraction === '') {
    return no('A price is digits with at most four decimals, such as 86.40.');
  }
  const value = Number(dollars) * ONE_DOLLAR + Number(fraction.padEnd(4, '0'));
  if (value === 0) return no('A price is above zero.');
  if (value > HIGHEST_PRICE) return no('The highest price is $199,999.99.');
  if (value >= ONE_DOLLAR && value % ONE_CENT !== 0) {
    return no('From $1.00 up, a price is in whole cents.');
  }
  return { ok: true, value };
}

function tick(price: number): number {
  return price >= ONE_DOLLAR ? ONE_CENT : 1;
}

function divide(amount: number, by: number): number {
  return (amount - (amount % by)) / by;
}

export function buyLimit(bestAsk: number): number {
  const limit = divide(bestAsk * 105, 100);
  return Math.min(limit - (limit % tick(limit)), HIGHEST_PRICE);
}

export function sellLimit(bestBid: number): number {
  const limit = divide(bestBid * 95 + 99, 100);
  const step = tick(limit);
  return Math.min(divide(limit + step - 1, step) * step, HIGHEST_PRICE);
}
