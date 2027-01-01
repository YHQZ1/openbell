import type { History, Sample, Side, Speed } from '../market/types';

export const SAMPLES_PER_COLUMN: Record<Speed, number> = { 1: 1, 10: 4, 100: 20 };
export const FULL_SHARES = 10_000;
export const MOST_ROWS = 160;
const MARGIN_ROWS = 14;
const SNAP_ROWS = 10;
const NEAR_SHARE = 0.05;
const NEAR_TICKS = 100;
const COVERED_LEVELS = 8;

export interface PriceRange {
  readonly low: number;
  readonly high: number;
  readonly step: number;
}

export function tickAt(price: number): number {
  return price >= 10_000 ? 100 : 1;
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
    let hidden = 0;
    for (let offset = 0; offset < stride; offset += 1) {
      const sample = history.at(bucket * stride + offset);
      if (!sample) continue;
      latest = sample;
      bought += sample.bought;
      sold += sample.sold;
      hidden += sample.hidden;
    }
    if (latest) found.push({ ...latest, bought, sold, hidden });
  }
  return found;
}

function niceSizes(base: number): number[] {
  const sizes: number[] = [];
  for (let scale = base; scale <= base * 1e9; scale *= 10) {
    sizes.push(scale, scale * 2, scale * 5);
    if (scale >= base * 10) sizes.push((scale * 5) / 2);
  }
  return sizes.sort((a, b) => a - b);
}

export function priceRange(samples: readonly Sample[]): PriceRange {
  const reference = samples.findLast((sample) => sample.last !== undefined)?.last;
  let low = Infinity;
  let high = -Infinity;
  const cover = (price: number) => {
    low = Math.min(low, price);
    high = Math.max(high, price);
  };
  for (const sample of samples) {
    if (sample.last !== undefined) cover(sample.last);
    for (const side of [sample.bids, sample.asks]) {
      const anchor = reference ?? side[0] ?? 0;
      const near = Math.max(anchor * NEAR_SHARE, NEAR_TICKS * tickAt(anchor));
      for (let at = 0; at < Math.min(side.length, COVERED_LEVELS * 2); at += 2) {
        const price = side[at] ?? 0;
        if (Math.abs(price - anchor) <= near) cover(price);
      }
    }
  }
  if (low > high) return { low: 0, high: 1000, step: 100 };
  const tick = tickAt(low);
  const widest = MOST_ROWS - 2 * (MARGIN_ROWS + SNAP_ROWS);
  const step = niceSizes(tick).find((size) => (high - low) / size <= widest) ?? high - low;
  const snap = SNAP_ROWS * step;
  return {
    low: Math.max(0, Math.floor((low - MARGIN_ROWS * step) / snap) * snap),
    high: Math.ceil((high + MARGIN_ROWS * step) / snap) * snap,
    step,
  };
}

export function rowCount(range: PriceRange): number {
  return (range.high - range.low) / range.step + 1;
}

export function priceToY(price: number, range: PriceRange, height: number): number {
  return ((range.high - price) / range.step + 0.5) * (height / rowCount(range));
}

export function yToPrice(y: number, range: PriceRange, height: number): number {
  return range.high - Math.floor(y / (height / rowCount(range))) * range.step;
}

export function priceLabels(range: PriceRange, height: number, spacing = 44): number[] {
  const most = Math.max(1, Math.floor(height / spacing));
  const span = range.high - range.low;
  const step = niceSizes(range.step).find((size) => span / size <= most) ?? span;
  const labels: number[] = [];
  for (let price = Math.ceil(range.low / step) * step; price <= range.high; price += step) {
    labels.push(price);
  }
  return labels;
}

export function depthRows(sample: Sample, range: PriceRange, side: Side): Map<number, number> {
  const ladder = side === 'buy' ? sample.bids : sample.asks;
  const rows = new Map<number, number>();
  const count = rowCount(range);
  for (let at = 0; at < ladder.length; at += 2) {
    const price = ladder[at] ?? 0;
    const row = (range.high - Math.floor(price / range.step) * range.step) / range.step;
    if (row >= 0 && row < count) rows.set(row, (rows.get(row) ?? 0) + (ladder[at + 1] ?? 0));
  }
  return rows;
}

export function sharesAt(
  sample: Sample,
  range: PriceRange,
  price: number,
): { buy: number; sell: number } {
  const row = (range.high - price) / range.step;
  return {
    buy: depthRows(sample, range, 'buy').get(row) ?? 0,
    sell: depthRows(sample, range, 'sell').get(row) ?? 0,
  };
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
