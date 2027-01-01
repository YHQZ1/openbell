import { DEPTH, TICK, type History, type Sample, type Side, type Speed } from '../market/types';

export const SAMPLES_PER_COLUMN: Record<Speed, number> = { 1: 1, 10: 4, 100: 20 };
export const FULL_SHARES = 10_000;
const MARGIN = 14 * TICK;
const SNAP = 10 * TICK;

export interface PriceRange {
  readonly low: number;
  readonly high: number;
}

export function columns(history: History, speed: Speed, most: number): Sample[] {
  const stride = SAMPLES_PER_COLUMN[speed];
  const lastBucket = Math.floor((history.end - 1) / stride);
  const firstBucket = Math.max(Math.ceil(history.first / stride), lastBucket - most + 1);
  const found: Sample[] = [];
  for (let bucket = firstBucket; bucket <= lastBucket; bucket += 1) {
    let latest: Sample | undefined;
    let bought = 0;
    let sold = 0;
    for (let offset = 0; offset < stride; offset += 1) {
      const sample = history.at(bucket * stride + offset);
      if (!sample) continue;
      latest = sample;
      bought += sample.bought;
      sold += sample.sold;
    }
    if (latest) found.push({ ...latest, bought, sold });
  }
  return found;
}

export function priceRange(samples: readonly Sample[]): PriceRange {
  let low = Infinity;
  let high = -Infinity;
  for (const sample of samples) {
    low = Math.min(low, sample.bid, sample.last);
    high = Math.max(high, sample.ask, sample.last);
  }
  if (low > high) return { low: 0, high: SNAP };
  return {
    low: Math.floor((low - MARGIN) / SNAP) * SNAP,
    high: Math.ceil((high + MARGIN) / SNAP) * SNAP,
  };
}

export function rowCount(range: PriceRange): number {
  return (range.high - range.low) / TICK + 1;
}

export function priceToY(price: number, range: PriceRange, height: number): number {
  return ((range.high - price) / TICK + 0.5) * (height / rowCount(range));
}

export function yToPrice(y: number, range: PriceRange, height: number): number {
  return range.high - Math.floor(y / (height / rowCount(range))) * TICK;
}

export function priceLabels(range: PriceRange, height: number, spacing = 44): number[] {
  const most = Math.max(1, Math.floor(height / spacing));
  const steps = [1, 2, 5, 10, 20, 25, 50, 100, 200, 500, 1000].map((ticks) => ticks * TICK);
  const span = range.high - range.low;
  const step = steps.find((size) => span / size <= most) ?? span;
  const labels: number[] = [];
  for (let price = Math.ceil(range.low / step) * step; price <= range.high; price += step) {
    labels.push(price);
  }
  return labels;
}

export function sharesAt(sample: Sample, price: number): { side: Side; shares: number } {
  const side = price <= sample.bid ? 'buy' : 'sell';
  const distance = side === 'buy' ? (sample.bid - price) / TICK : (price - sample.ask) / TICK;
  if (distance < 0 || distance >= DEPTH) return { side, shares: 0 };
  const shares = (side === 'buy' ? sample.bidShares : sample.askShares)[distance] ?? 0;
  return { side, shares };
}

export function tradeRadius(shares: number, speed: Speed): number {
  const typical = 400 * SAMPLES_PER_COLUMN[speed];
  if (shares < typical * 2) return 0;
  return Math.min(5, 1.5 * Math.sqrt(shares / typical));
}

export function heatStep(shares: number, steps: number): number {
  if (shares <= 0) return 0;
  const strength = Math.sqrt(Math.min(1, shares / FULL_SHARES));
  return Math.max(1, Math.round(strength * (steps - 1)));
}

const TIME_STEPS = [30, 60, 120, 300, 600, 900, 1800].map((seconds) => seconds * 1000);

export function timeLabels(
  samples: readonly Sample[],
  columnWidth: number,
  spacing = 90,
): { column: number; time: number }[] {
  const first = samples[0];
  const second = samples[1];
  if (!first || !second) return [];
  const needed = (spacing / columnWidth) * (second.time - first.time);
  const step = TIME_STEPS.find((size) => size >= needed) ?? 3_600_000;
  const labels: { column: number; time: number }[] = [];
  samples.forEach((sample, column) => {
    const before = samples[column - 1];
    if (before && Math.floor(sample.time / step) > Math.floor(before.time / step)) {
      labels.push({ column, time: Math.floor(sample.time / step) * step });
    }
  });
  return labels;
}
