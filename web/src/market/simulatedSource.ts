import { seededRandom } from './random';
import { SimulatedBook } from './simulatedBook';
import { STEP_MS, type Instrument, type MarketSource, type MarketState, type Speed } from './types';

export const SESSION = {
  date: '2027-01-04',
  open: 9.5 * 3_600_000,
  close: 16 * 3_600_000,
};

export const START_TIME = 10.5 * 3_600_000;
export const MAX_FRAME_MS = 100;
const LEVELS = 20;

export const INSTRUMENTS: readonly Required<Instrument>[] = [
  { symbol: 'QNCE', name: 'Quince Orbital', previousClose: 241_300 },
  { symbol: 'VLMR', name: 'Velmora Looms', previousClose: 87_900 },
  { symbol: 'TDPL', name: 'Tidepool Robotics', previousClose: 1_124_500 },
  { symbol: 'KETL', name: 'Lumen Kettle', previousClose: 52_600 },
  { symbol: 'ZPHQ', name: 'Zephyr Quartz', previousClose: 402_800 },
];

export type FrameScheduler = (frame: (now: number) => void) => () => void;

export interface SimulatedSource extends MarketSource {
  advance(elapsedMs: number): void;
}

export function createSimulatedSource(seed: number, schedule: FrameScheduler): SimulatedSource {
  const listeners = new Set<() => void>();
  let books = new Map<string, SimulatedBook>();
  let time = SESSION.open;
  let symbol = INSTRUMENTS[0]?.symbol ?? '';
  let paused = false;
  let speed: Speed = 1;
  let owed = 0;
  let state: MarketState | undefined;
  let stopFrames: (() => void) | undefined;
  let previousFrame: number | undefined;

  function step(): void {
    time += STEP_MS;
    for (const book of books.values()) book.step(time);
  }

  function open(): void {
    books = new Map(
      INSTRUMENTS.map((instrument, index) => [
        instrument.symbol,
        new SimulatedBook(instrument.previousClose, seededRandom(seed * 31 + index)),
      ]),
    );
    time = SESSION.open;
    owed = 0;
    while (time < START_TIME) step();
  }

  function selected(): SimulatedBook {
    const book = books.get(symbol);
    if (!book) throw new Error(`unknown symbol ${symbol}`);
    return book;
  }

  function changed(): void {
    state = undefined;
    for (const listener of listeners) listener();
  }

  function advance(elapsedMs: number): void {
    if (paused || time >= SESSION.close) return;
    owed += Math.min(elapsedMs, MAX_FRAME_MS) * speed;
    if (owed < STEP_MS) return;
    while (owed >= STEP_MS && time < SESSION.close) {
      owed -= STEP_MS;
      step();
    }
    changed();
  }

  function frame(now: number): void {
    if (previousFrame !== undefined) advance(now - previousFrame);
    previousFrame = now;
  }

  open();

  return {
    kind: 'simulated',
    day: { start: SESSION.open, end: SESSION.close },
    advance,
    read() {
      if (!state) {
        const book = selected();
        state = {
          connection: 'live',
          problem: undefined,
          date: SESSION.date,
          instruments: INSTRUMENTS,
          status: time >= SESSION.close ? 'finished' : 'playing',
          faults: 0,
          symbol,
          time,
          paused,
          speed,
          lastPrice: book.lastPrice,
          book: book.book(LEVELS),
          trades: book.trades,
          history: book.samples,
        };
      }
      return state;
    },
    subscribe(listener) {
      listeners.add(listener);
      if (!stopFrames) {
        previousFrame = undefined;
        stopFrames = schedule(frame);
      }
      return () => {
        listeners.delete(listener);
        if (listeners.size === 0) {
          stopFrames?.();
          stopFrames = undefined;
        }
      };
    },
    select(next) {
      if (!books.has(next)) throw new Error(`unknown symbol ${next}`);
      symbol = next;
      changed();
    },
    setPaused(next) {
      paused = next;
      changed();
    },
    setSpeed(next) {
      speed = next;
      owed = 0;
      changed();
    },
    restart() {
      open();
      paused = false;
      changed();
    },
  };
}
