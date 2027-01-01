import { describe, expect, it } from 'vitest';
import { ladder } from '../market/ladder';
import type { Sample } from '../market/types';
import { heatStep } from '../view/chart';
import { COLORS, rgb } from '../view/colors';
import {
  AXIS_WIDTH,
  BUY_RAMP,
  COLUMN_WIDTH,
  drawHeat,
  drawPrice,
  HEAT_STEPS,
  SELL_RAMP,
  TIME_HEIGHT,
  type Scene,
} from './draw';

const range = { low: 10_000, high: 10_900, step: 100 };
const width = 400;
const height = 200;

function sample(time: number, last: number | undefined, bought = 0): Sample {
  return {
    time,
    bids: ladder([{ price: 10_300, shares: 2_500 }]),
    asks: ladder([{ price: 10_500, shares: 10_000 }]),
    last,
    bought,
    sold: 0,
    hidden: 0,
  };
}

function scene(changes: Partial<Scene> = {}): Scene {
  const samples = [sample(1_000, undefined), sample(1_500, 10_400), sample(2_000, 10_500, 5_000)];
  return { samples, speed: 1, range, width, height, pointer: undefined, ...changes };
}

function recorder() {
  const calls: { name: string; args: unknown[]; fill: unknown }[] = [];
  const images: ImageData[] = [];
  const target: Record<string, unknown> = {
    createImageData: (columns: number, rows: number) => ({
      width: columns,
      height: rows,
      data: new Uint8ClampedArray(columns * rows * 4),
    }),
    putImageData: (image: ImageData) => images.push(image),
  };
  const context = new Proxy(target, {
    get: (found, name: string) =>
      found[name] ?? ((...args: unknown[]) => calls.push({ name, args, fill: target.fillStyle })),
  }) as unknown as CanvasRenderingContext2D;
  const named = (name: string) => calls.filter((call) => call.name === name);
  return { context, images, named };
}

function buffer(context: CanvasRenderingContext2D) {
  return { width: 0, height: 0, getContext: () => context } as unknown as HTMLCanvasElement;
}

describe('price chart', () => {
  it('draws only from the first trade, left to right and higher prices higher up', () => {
    const { context, named } = recorder();
    drawPrice(context, scene());
    const points = named('lineTo').map(({ args }) => args as [number, number]);
    expect(points).toHaveLength(2);
    const [[x1, y1] = [0, 0], [x2, y2] = [0, 0]] = points;
    expect(x2 - x1).toBe(COLUMN_WIDTH);
    expect(y2).toBeLessThan(y1);
  });

  it('puts the last price beside the end of the line', () => {
    const { context, named } = recorder();
    drawPrice(context, scene());
    const end = named('lineTo').at(-1)?.args[1];
    const label = named('fillText').find(({ args }) => args[0] === '1.05');
    expect(label?.args[2]).toBe(end);
    expect(named('fillRect').some(({ fill }) => fill === COLORS.accent)).toBe(true);
  });

  it('has no price label before the first trade', () => {
    const { context, named } = recorder();
    drawPrice(context, scene({ samples: [sample(1_000, undefined)] }));
    expect(named('lineTo')).toEqual([]);
    expect(named('fillRect').some(({ fill }) => fill === COLORS.accent)).toBe(false);
  });

  it('draws a crosshair under the pointer', () => {
    const plain = recorder();
    drawPrice(plain.context, scene());
    const pointed = recorder();
    drawPrice(pointed.context, scene({ pointer: { column: 2, y: 40 } }));
    const lines = pointed.named('fillRect').slice(plain.named('fillRect').length);
    expect(lines.map(({ args }) => args)).toEqual([
      [Math.round(width - AXIS_WIDTH - COLUMN_WIDTH / 2), 0, 1, height],
      [0, 40, width - AXIS_WIDTH, 1],
    ]);
  });
});

describe('depth heatmap', () => {
  it('colours each price by side and by how many shares wait there', () => {
    const { context, images } = recorder();
    drawHeat(context, scene(), buffer(context));
    const image = images[0];
    if (!image) throw new Error('nothing was painted');
    expect([image.width, image.height]).toEqual([3, 10]);
    const pixel = (price: number) => {
      const at = ((range.high - price) / range.step) * image.width * 4;
      return [...image.data.slice(at, at + 3)];
    };
    expect(pixel(10_300)).toEqual(BUY_RAMP[heatStep(2_500, HEAT_STEPS)]);
    expect(pixel(10_500)).toEqual(SELL_RAMP[heatStep(10_000, HEAT_STEPS)]);
    expect(pixel(10_400)).toEqual(rgb(COLORS.background));
  });

  it('fills the plot up to the price axis and the time axis', () => {
    const { context, named } = recorder();
    drawHeat(context, scene(), buffer(context));
    expect(named('drawImage')[0]?.args.slice(1)).toEqual([
      width - AXIS_WIDTH - 3 * COLUMN_WIDTH,
      0,
      3 * COLUMN_WIDTH,
      height - TIME_HEIGHT,
    ]);
  });

  it('marks large trades only', () => {
    const { context, named } = recorder();
    drawHeat(context, scene(), buffer(context));
    expect(named('arc')).toHaveLength(1);
    expect(named('arc')[0]?.args[0]).toBe(width - AXIS_WIDTH - COLUMN_WIDTH / 2);
  });

  it('labels the time where there is room', () => {
    const { context, named } = recorder();
    const samples = Array.from({ length: 100 }, (_, index) => sample(index * 500, 10_400));
    drawHeat(context, scene({ samples }), buffer(context));
    expect(named('fillText').map(({ args }) => args[0])).toContain('00:00:30');
  });

  it('draws nothing before there is any history', () => {
    const { context, named } = recorder();
    drawHeat(context, scene({ samples: [] }), buffer(context));
    expect(named('drawImage')).toEqual([]);
  });
});
