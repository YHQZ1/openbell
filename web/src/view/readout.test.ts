import { describe, expect, it } from 'vitest';
import { rowText, waitingText } from './readout';

describe('the heatmap readout', () => {
  it('names one price, or the prices a coarse row covers', () => {
    expect(rowText(100_000, { low: 0, high: 0, step: 100 })).toBe('10.00');
    expect(rowText(100_000, { low: 0, high: 0, step: 500 })).toBe('10.00 to 10.04');
    expect(rowText(5, { low: 0, high: 0, step: 1 })).toBe('0.0005');
    expect(rowText(5, { low: 0, high: 0, step: 5 })).toBe('0.0005 to 0.0009');
  });

  it('says who is waiting there', () => {
    expect(waitingText({ buy: 0, sell: 0 })).toBe('nothing waiting');
    expect(waitingText({ buy: 1_200, sell: 0 })).toBe('1,200 shares waiting to buy');
    expect(waitingText({ buy: 5, sell: 7 })).toBe(
      '5 shares waiting to buy, 7 shares waiting to sell',
    );
  });
});
