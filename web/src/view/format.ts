const UNITS_PER_DOLLAR = 10_000;
const UNITS_PER_CENT = 100;

const whole = new Intl.NumberFormat('en-US');
const dates = new Intl.DateTimeFormat('en-GB', {
  weekday: 'short',
  day: 'numeric',
  month: 'short',
  year: 'numeric',
  timeZone: 'UTC',
});

export function formatPrice(units: number): string {
  const size = Math.abs(units);
  const dollars = Math.floor(size / UNITS_PER_DOLLAR);
  const fraction = String(size % UNITS_PER_DOLLAR).padStart(4, '0');
  const decimals = size % UNITS_PER_CENT === 0 ? fraction.slice(0, 2) : fraction;
  return `${units < 0 ? '-' : ''}${whole.format(dollars)}.${decimals}`;
}

export function formatChange(price: number, previousClose: number): string {
  const change = price - previousClose;
  const mark = change > 0 ? '▲ +' : change < 0 ? '▼ -' : '';
  const size = Math.abs(change);
  const percent = ((size / previousClose) * 100).toFixed(2);
  return `${mark}${formatPrice(size)} (${percent}%)`;
}

export function formatShares(shares: number): string {
  return whole.format(shares);
}

export function formatClock(msSinceMidnight: number, withSeconds = true): string {
  const seconds = Math.floor(msSinceMidnight / 1000);
  const parts = [Math.floor(seconds / 3600), Math.floor(seconds / 60) % 60];
  if (withSeconds) parts.push(seconds % 60);
  return parts.map((part) => String(part).padStart(2, '0')).join(':');
}

export function formatDate(isoDate: string): string {
  return dates.format(new Date(`${isoDate}T00:00:00Z`));
}

export function formatMoney(units: number): string {
  return `$${formatPrice(units)}`;
}
