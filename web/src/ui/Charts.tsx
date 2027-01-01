import { useEffect, useRef, type PointerEvent } from 'react';
import type { History, MarketSource } from '../market/types';
import { columns, priceRange, sharesAt, yToPrice } from '../view/chart';
import { formatClock, formatPrice } from '../view/format';
import { rowText, waitingText } from '../view/readout';
import { setText } from './dom';
import {
  AXIS_WIDTH,
  BUY_RAMP,
  COLUMN_WIDTH,
  drawHeat,
  drawPrice,
  HEAT_STEPS,
  SELL_RAMP,
  TIME_HEIGHT,
} from './draw';

const LEGEND_STEPS = [12, 24, 36, 48, HEAT_STEPS - 1];
const CALM_REDRAW_MS = 1000;

interface Pointer {
  readonly plot: 'price' | 'heat';
  readonly x: number;
  readonly y: number;
}

function fit(canvas: HTMLCanvasElement) {
  const { clientWidth: width, clientHeight: height } = canvas;
  const context = canvas.getContext('2d');
  if (!context || width <= AXIS_WIDTH || height <= TIME_HEIGHT) return undefined;
  const ratio = window.devicePixelRatio;
  const pixelWidth = Math.round(width * ratio);
  const pixelHeight = Math.round(height * ratio);
  if (canvas.width !== pixelWidth || canvas.height !== pixelHeight) {
    canvas.width = pixelWidth;
    canvas.height = pixelHeight;
  }
  context.setTransform(ratio, 0, 0, ratio, 0, 0);
  return { context, width, height };
}

export function Charts({ source }: { readonly source: MarketSource }) {
  const priceCanvas = useRef<HTMLCanvasElement>(null);
  const heatCanvas = useRef<HTMLCanvasElement>(null);
  const readout = useRef<HTMLSpanElement>(null);
  const pointer = useRef<Pointer>(undefined);
  const redraw = useRef<() => void>(undefined);

  useEffect(() => {
    const price = priceCanvas.current;
    const heat = heatCanvas.current;
    if (!price || !heat) return;
    const buffer = document.createElement('canvas');
    const calm = window.matchMedia('(prefers-reduced-motion: reduce)');
    let drawn = '';
    let drawnFrom: History | undefined;
    let drawnAt = 0;

    const draw = () => {
      const priceSurface = fit(price);
      const heatSurface = fit(heat);
      if (!priceSurface || !heatSurface) return;
      const state = source.read();
      const most = Math.floor((heatSurface.width - AXIS_WIDTH) / COLUMN_WIDTH);
      const samples = columns(state.history, state.speed, most);
      const range = priceRange(samples);
      const at = pointer.current;
      let column: number | undefined;
      if (at) {
        const left = heatSurface.width - AXIS_WIDTH - samples.length * COLUMN_WIDTH;
        const found = Math.floor((at.x - left) / COLUMN_WIDTH);
        if (found >= 0 && found < samples.length) column = found;
      }
      const hovered = (plot: Pointer['plot']) =>
        column === undefined ? undefined : { column, y: at?.plot === plot ? at.y : undefined };

      drawPrice(priceSurface.context, {
        samples,
        speed: state.speed,
        range,
        width: priceSurface.width,
        height: priceSurface.height,
        pointer: hovered('price'),
      });
      drawHeat(
        heatSurface.context,
        {
          samples,
          speed: state.speed,
          range,
          width: heatSurface.width,
          height: heatSurface.height,
          pointer: hovered('heat'),
        },
        buffer,
      );

      const sample = column === undefined ? undefined : samples[column];
      let text = '';
      if (sample && at) {
        const last = sample.last === undefined ? 'no trade yet' : formatPrice(sample.last);
        text = `${formatClock(sample.time)} · last ${last}`;
        const plotHeight = heatSurface.height - TIME_HEIGHT;
        if (at.plot === 'heat' && at.y < plotHeight) {
          const level = yToPrice(at.y, range, plotHeight);
          const row = rowText(level, range);
          text = `${formatClock(sample.time)} · ${row} · ${waitingText(sharesAt(sample, range, level))}`;
        }
      }
      setText(readout.current, text);
    };

    const follow = () => {
      const state = source.read();
      const key = `${state.speed} ${state.history.end}`;
      if (key === drawn && state.history === drawnFrom) return;
      const sameView = state.history === drawnFrom && drawn.startsWith(`${state.speed} `);
      const now = performance.now();
      if (calm.matches && sameView && now - drawnAt < CALM_REDRAW_MS) return;
      drawnFrom = state.history;
      drawn = key;
      drawnAt = now;
      draw();
    };

    redraw.current = draw;
    follow();
    const observer = new ResizeObserver(draw);
    observer.observe(price);
    observer.observe(heat);
    const unsubscribe = source.subscribe(follow);
    return () => {
      observer.disconnect();
      unsubscribe();
    };
  }, [source]);

  const track = (plot: Pointer['plot'], event: PointerEvent<HTMLCanvasElement>) => {
    const box = event.currentTarget.getBoundingClientRect();
    pointer.current = { plot, x: event.clientX - box.left, y: event.clientY - box.top };
    redraw.current?.();
  };
  const leave = () => {
    pointer.current = undefined;
    redraw.current?.();
  };

  return (
    <div className="charts">
      <section className="panel price" aria-labelledby="price-title">
        <h2 id="price-title">Price</h2>
        <div className="plot">
          <canvas
            ref={priceCanvas}
            role="img"
            aria-label="Last traded price over recent market time"
            onPointerMove={(event) => {
              track('price', event);
            }}
            onPointerLeave={leave}
          />
        </div>
      </section>
      <section className="panel heat" aria-labelledby="heat-title">
        <div className="panel-head">
          <h2 id="heat-title">Depth over time</h2>
          <div className="legend">
            {[
              { label: 'Buyers', steps: BUY_RAMP },
              { label: 'Sellers', steps: SELL_RAMP },
            ].map(({ label, steps }) => (
              <span key={label}>
                {LEGEND_STEPS.map((step) => (
                  <i key={step} style={{ background: `rgb(${String(steps[step])})` }} />
                ))}
                {label}
              </span>
            ))}
            <span className="muted">brighter = more shares waiting</span>
            <span className="muted">● large trades</span>
          </div>
        </div>
        <div className="plot">
          <span ref={readout} className="readout" />
          <canvas
            ref={heatCanvas}
            role="img"
            aria-label="Heatmap of shares waiting at each price over recent market time. The order book table gives the current values."
            onPointerMove={(event) => {
              track('heat', event);
            }}
            onPointerLeave={leave}
          />
        </div>
      </section>
    </div>
  );
}
