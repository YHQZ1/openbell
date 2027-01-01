import { tickAt, type PriceRange } from './chart';
import { formatPrice, formatShares } from './format';

export function rowText(price: number, range: PriceRange): string {
  const tick = tickAt(price);
  return range.step <= tick
    ? formatPrice(price)
    : `${formatPrice(price)} to ${formatPrice(price + range.step - tick)}`;
}

export function waitingText({ buy, sell }: { buy: number; sell: number }): string {
  const parts: string[] = [];
  if (buy > 0) parts.push(`${formatShares(buy)} shares waiting to buy`);
  if (sell > 0) parts.push(`${formatShares(sell)} shares waiting to sell`);
  return parts.length === 0 ? 'nothing waiting' : parts.join(', ');
}
