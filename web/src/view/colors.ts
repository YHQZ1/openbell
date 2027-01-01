export type Rgb = readonly [number, number, number];

export const COLORS = {
  background: '#08090b',
  panel: '#101216',
  line: '#23272d',
  text: '#eef0f2',
  muted: '#8b929b',
  buy: '#4c95f0',
  sell: '#e5832a',
  buyFill: '#15304f',
  sellFill: '#4a2b10',
  error: '#ff9d76',
  scrim: '#000000b3',
  crosshair: '#eef0f273',
} as const;

export const BUY_PEAK = '#d6ecff';
export const SELL_PEAK = '#ffe9cc';

export function rgb(hex: string): Rgb {
  const value = Number.parseInt(hex.slice(1), 16);
  return [value >> 16, (value >> 8) & 255, value & 255];
}

export function ramp(from: string, through: string, to: string, steps: number): Rgb[] {
  const stops = [rgb(from), rgb(through), rgb(to)] as const;
  return Array.from({ length: steps }, (_, step) => {
    const position = (step / (steps - 1)) * 2;
    const start = position < 1 ? stops[0] : stops[1];
    const end = position < 1 ? stops[1] : stops[2];
    const part = position < 1 ? position : position - 1;
    const mix = (channel: 0 | 1 | 2) =>
      Math.round(start[channel] + (end[channel] - start[channel]) * part);
    return [mix(0), mix(1), mix(2)];
  });
}
