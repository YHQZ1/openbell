import { describe, expect, it } from 'vitest';
import { BUY_PEAK, COLORS, ramp, rgb, SELL_PEAK, type Rgb } from './colors';

const brightness = ([r, g, b]: Rgb) => 0.2126 * r + 0.7152 * g + 0.0722 * b;

describe('heatmap colours', () => {
  it.each([
    [COLORS.buy, BUY_PEAK],
    [COLORS.sell, SELL_PEAK],
  ])('only ever get brighter from the background through %s', (colour, peak) => {
    const steps = ramp(COLORS.background, colour, peak, 64);
    const levels = steps.map(brightness);
    expect(levels).toEqual([...levels].sort((a, b) => a - b));
    expect(steps[0]).toEqual(rgb(COLORS.background));
    expect(steps.at(-1)).toEqual(rgb(peak));
  });
});
