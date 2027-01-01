import { ladder } from './ladder';
import { Ring } from './ring';
import {
  HISTORY,
  SHOWN_TRADES,
  type MarketSource,
  type MarketState,
  type Sample,
  type Speed,
} from './types';
import { parseMessage, type ServerMessage, type Update } from './wire';

export const FIRST_RETRY_MS = 500;
export const LONGEST_RETRY_MS = 10_000;
export const RECORDED_DAY = { start: 3 * 3_600_000, end: 20 * 3_600_000 };
export const BACK_FOR_MS = 5_000;

export interface Socket {
  send(text: string): void;
  close(): void;
}

export interface SocketEvents {
  message(data: unknown): void;
  closed(): void;
}

export type Connect = (events: SocketEvents) => Socket;
export type Delay = (ms: number, run: () => void) => void;

type Command =
  | { type: 'select'; symbol: string }
  | { type: 'pause'; paused: boolean }
  | { type: 'speed'; speed: Speed }
  | { type: 'restart' };

function emptyStock() {
  return {
    lastPrice: undefined,
    book: { bids: [], asks: [] },
    trades: [],
    history: new Ring<Sample>(HISTORY),
  };
}

const STATUS = { complete: 'finished', 'cut-off': 'cut-off', failed: 'failed' } as const;

export function createReplaySource(connect: Connect, delay: Delay): MarketSource {
  return createServiceSource('recorded', connect, delay);
}

export function createLiveSource(connect: Connect, delay: Delay): MarketSource {
  return createServiceSource('live', connect, delay);
}

function createServiceSource(
  kind: 'recorded' | 'live',
  connect: Connect,
  delay: Delay,
): MarketSource {
  const listeners = new Set<() => void>();
  const first = emptyStock();
  let history = first.history;
  let state: MarketState = {
    connection: 'connecting',
    problem: undefined,
    date: undefined,
    instruments: [],
    symbol: undefined,
    time: undefined,
    paused: false,
    speed: 1,
    status: 'seeking',
    faults: 0,
    ...first,
  };
  let socket: Socket;
  let retry = FIRST_RETRY_MS;
  let asked = false;
  let wantedPaused = false;
  let wantedSpeed: Speed = 1;
  let away = false;

  function change(next: Partial<MarketState>): void {
    state = { ...state, ...next };
    for (const listener of listeners) listener();
  }

  function cleared(): Partial<MarketState> {
    const stock = emptyStock();
    history = stock.history;
    return stock;
  }

  function send(command: Command): void {
    if (state.connection === 'live') socket.send(JSON.stringify({ v: 1, ...command }));
  }

  function ask(): void {
    const symbol = state.symbol;
    if (asked || symbol === undefined) return;
    if (!state.instruments.some((instrument) => instrument.symbol === symbol)) return;
    asked = true;
    send({ type: 'select', symbol });
  }

  function apply(update: Update): void {
    const shared = {
      time: update.time,
      paused: update.paused,
      speed: update.speed,
      status: update.ended ? STATUS[update.ended] : update.seeking ? 'seeking' : 'playing',
      faults: update.faults,
    } as const;
    if (update.symbol === undefined || update.symbol !== state.symbol) {
      change(shared);
      return;
    }
    for (const sample of update.samples) {
      history.push({ ...sample, bids: ladder(sample.bids), asks: ladder(sample.asks) });
    }
    change({
      ...shared,
      lastPrice: update.last,
      book: { bids: update.bids, asks: update.asks },
      trades: [...update.trades, ...state.trades].slice(0, SHOWN_TRADES),
    });
  }

  function follow(message: Extract<ServerMessage, { type: 'feed' }>): void {
    if (kind !== 'live') return;
    const back = message.state === 'live' && away;
    if (message.state === 'lost') away = true;
    if (message.state === 'live') away = false;
    const broken =
      message.state === 'broken'
        ? { ...cleared(), instruments: [], time: undefined, problem: message.reason }
        : {};
    change({ ...broken, exchange: back ? 'back' : message.state, date: message.date });
    if (back) {
      delay(BACK_FOR_MS, () => {
        if (state.exchange === 'back') change({ exchange: 'live' });
      });
    }
  }

  function receive(message: ServerMessage): void {
    switch (message.type) {
      case 'hello':
        retry = FIRST_RETRY_MS;
        asked = false;
        away = false;
        change({
          ...cleared(),
          connection: 'live',
          problem: undefined,
          date: message.date,
          instruments: [],
          time: undefined,
          status: 'seeking',
          faults: 0,
          exchange: kind === 'live' ? 'connecting' : undefined,
        });
        if (wantedSpeed !== 1) send({ type: 'speed', speed: wantedSpeed });
        if (wantedPaused) send({ type: 'pause', paused: true });
        break;
      case 'instruments':
        change({ instruments: message.symbols.map((symbol) => ({ symbol })) });
        ask();
        break;
      case 'stock':
        if (message.symbol === state.symbol) {
          change({ ...cleared(), trades: message.trades, problem: undefined });
        }
        break;
      case 'update':
        apply(message);
        break;
      case 'feed':
        follow(message);
        break;
      case 'error':
        change({ problem: message.message });
        break;
    }
  }

  function open(): void {
    let current = true;
    const drop = () => {
      if (!current) return;
      current = false;
      change({ connection: 'disconnected' });
      delay(retry, () => {
        change({ connection: 'connecting', problem: undefined });
        open();
      });
      retry = Math.min(retry * 2, LONGEST_RETRY_MS);
    };
    socket = connect({
      message(data) {
        if (!current) return;
        const message = parseMessage(data);
        if (message) {
          receive(message);
          return;
        }
        socket.close();
        drop();
        change({ problem: 'The service sent a message this page cannot read' });
      },
      closed: drop,
    });
  }

  open();

  return {
    kind,
    day: kind === 'recorded' ? RECORDED_DAY : undefined,
    read: () => state,
    subscribe(listener) {
      listeners.add(listener);
      return () => {
        listeners.delete(listener);
      };
    },
    select(symbol) {
      if (symbol === state.symbol) return;
      change({ ...cleared(), symbol });
      asked = false;
      ask();
    },
    setPaused(paused) {
      if (kind === 'live') return;
      wantedPaused = paused;
      send({ type: 'pause', paused });
    },
    setSpeed(speed) {
      if (kind === 'live') return;
      wantedSpeed = speed;
      send({ type: 'speed', speed });
    },
    restart() {
      if (kind === 'live') return;
      wantedPaused = false;
      send({ type: 'restart' });
    },
  };
}
