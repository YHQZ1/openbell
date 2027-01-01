import { DEPTH, TICK, type Sample, type Speed } from '../market/types';
import {
  heatStep,
  priceLabels,
  priceToY,
  rowCount,
  timeLabels,
  tradeRadius,
  type PriceRange,
} from '../view/chart';
import { BUY_PEAK, COLORS, ramp, rgb, SELL_PEAK, type Rgb } from '../view/colors';
import { formatClock, formatPrice } from '../view/format';

export const AXIS_WIDTH = 60;
export const TIME_HEIGHT = 20;
export const COLUMN_WIDTH = 3;
export const HEAT_STEPS = 64;

export const BUY_RAMP = ramp(COLORS.background, COLORS.buy, BUY_PEAK, HEAT_STEPS);
export const SELL_RAMP = ramp(COLORS.background, COLORS.sell, SELL_PEAK, HEAT_STEPS);

const FONT = '11px ui-monospace, SFMono-Regular, Menlo, Consolas, monospace';

export interface Scene {
  readonly samples: readonly Sample[];
  readonly speed: Speed;
  readonly range: PriceRange;
  readonly width: number;
  readonly height: number;
  readonly pointer: { readonly column: number; readonly y: number | undefined } | undefined;
}

function plotLeft(scene: Scene): number {
  return scene.width - AXIS_WIDTH - scene.samples.length * COLUMN_WIDTH;
}

function columnX(scene: Scene, column: number): number {
  return plotLeft(scene) + (column + 0.5) * COLUMN_WIDTH;
}

function axis(
  context: CanvasRenderingContext2D,
  scene: Scene,
  plotHeight: number,
  taken?: number,
): void {
  context.font = FONT;
  context.textBaseline = 'middle';
  context.textAlign = 'left';
  for (const price of priceLabels(scene.range, plotHeight)) {
    const y = priceToY(price, scene.range, plotHeight);
    if (y < 7 || y > plotHeight - 7) continue;
    if (taken !== undefined && Math.abs(y - taken) < 14) continue;
    context.fillStyle = COLORS.line;
    context.fillRect(scene.width - AXIS_WIDTH, Math.round(y), 4, 1);
    context.fillStyle = COLORS.muted;
    context.fillText(formatPrice(price), scene.width - AXIS_WIDTH + 8, y);
  }
  context.fillStyle = COLORS.line;
  context.fillRect(scene.width - AXIS_WIDTH, 0, 1, plotHeight);
}

function crosshair(context: CanvasRenderingContext2D, scene: Scene, plotHeight: number): void {
  const pointer = scene.pointer;
  if (!pointer) return;
  context.fillStyle = 'rgba(215, 218, 222, 0.45)';
  context.fillRect(Math.round(columnX(scene, pointer.column)), 0, 1, plotHeight);
  if (pointer.y !== undefined) {
    context.fillRect(0, Math.round(pointer.y), scene.width - AXIS_WIDTH, 1);
  }
}

export function drawPrice(context: CanvasRenderingContext2D, scene: Scene): void {
  const { samples, range, width, height } = scene;
  context.clearRect(0, 0, width, height);
  context.fillStyle = COLORS.line;
  for (const price of priceLabels(range, height)) {
    context.fillRect(0, Math.round(priceToY(price, range, height)), width - AXIS_WIDTH, 1);
  }
  context.strokeStyle = COLORS.text;
  context.lineWidth = 1.5;
  context.lineJoin = 'round';
  context.beginPath();
  samples.forEach((sample, column) => {
    context.lineTo(columnX(scene, column), priceToY(sample.last, range, height));
  });
  context.stroke();
  const latest = samples.at(-1);
  const y = latest && priceToY(latest.last, range, height);
  axis(context, scene, height, y);
  if (latest && y !== undefined) {
    context.fillStyle = COLORS.accent;
    context.fillRect(width - AXIS_WIDTH + 2, y - 8, AXIS_WIDTH - 2, 16);
    context.fillStyle = COLORS.background;
    context.fillText(formatPrice(latest.last), width - AXIS_WIDTH + 8, y);
  }
  crosshair(context, scene, height);
}

function heatImage(image: ImageData, samples: readonly Sample[], range: PriceRange): void {
  const background = rgb(COLORS.background);
  const pixels = image.data;
  for (let offset = 0; offset < pixels.length; offset += 4) {
    pixels.set(background, offset);
    pixels[offset + 3] = 255;
  }
  const paint = (column: number, price: number, color: Rgb | undefined) => {
    const row = (range.high - price) / TICK;
    if (!color || row < 0 || row >= image.height) return;
    pixels.set(color, (row * image.width + column) * 4);
  };
  samples.forEach((sample, column) => {
    for (let distance = 0; distance < DEPTH; distance += 1) {
      const bid = sample.bidShares[distance] ?? 0;
      const ask = sample.askShares[distance] ?? 0;
      paint(column, sample.bid - distance * TICK, BUY_RAMP[heatStep(bid, HEAT_STEPS)]);
      paint(column, sample.ask + distance * TICK, SELL_RAMP[heatStep(ask, HEAT_STEPS)]);
    }
  });
}

export function drawHeat(
  context: CanvasRenderingContext2D,
  scene: Scene,
  buffer: HTMLCanvasElement,
): void {
  const { samples, speed, range, width, height } = scene;
  const plotHeight = height - TIME_HEIGHT;
  context.clearRect(0, 0, width, height);
  if (samples.length === 0) return;

  buffer.width = samples.length;
  buffer.height = rowCount(range);
  const painter = buffer.getContext('2d');
  if (!painter) return;
  const image = painter.createImageData(buffer.width, buffer.height);
  heatImage(image, samples, range);
  painter.putImageData(image, 0, 0);
  context.imageSmoothingEnabled = false;
  context.drawImage(buffer, plotLeft(scene), 0, samples.length * COLUMN_WIDTH, plotHeight);

  context.fillStyle = COLORS.text;
  context.strokeStyle = COLORS.background;
  context.lineWidth = 1;
  samples.forEach((sample, column) => {
    const radius = tradeRadius(sample.bought + sample.sold, speed);
    if (radius === 0) return;
    context.beginPath();
    context.arc(columnX(scene, column), priceToY(sample.last, range, plotHeight), radius, 0, 7);
    context.fill();
    context.stroke();
  });

  axis(context, scene, plotHeight);
  context.fillStyle = COLORS.muted;
  context.textAlign = 'center';
  for (const label of timeLabels(samples, COLUMN_WIDTH)) {
    const x = columnX(scene, label.column);
    if (x < 24 || x > width - AXIS_WIDTH - 24) continue;
    context.fillText(
      formatClock(label.time, label.time % 60_000 !== 0),
      x,
      height - TIME_HEIGHT / 2,
    );
  }
  crosshair(context, scene, plotHeight);
}
