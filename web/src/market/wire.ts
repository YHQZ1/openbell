import {
  DEPTH,
  SHOWN_TRADES,
  SPEEDS,
  type Feed,
  type Level,
  type Speed,
  type Trade,
} from './types';

const VERSION = 1;
const MOST_SAMPLES = 4_096;

export interface WireSample {
  readonly time: number;
  readonly bids: readonly Level[];
  readonly asks: readonly Level[];
  readonly last: number | undefined;
  readonly bought: number;
  readonly sold: number;
  readonly hidden: number;
}

export interface Update {
  readonly type: 'update';
  readonly time: number;
  readonly paused: boolean;
  readonly speed: Speed;
  readonly seeking: boolean;
  readonly ended: 'complete' | 'cut-off' | 'failed' | undefined;
  readonly faults: number;
  readonly symbol: string | undefined;
  readonly last: number | undefined;
  readonly bids: readonly Level[];
  readonly asks: readonly Level[];
  readonly trades: readonly Trade[];
  readonly samples: readonly WireSample[];
}

export type ServerMessage =
  | { readonly type: 'hello'; readonly date: string | undefined }
  | { readonly type: 'instruments'; readonly symbols: readonly string[] }
  | { readonly type: 'stock'; readonly symbol: string; readonly trades: readonly Trade[] }
  | { readonly type: 'error'; readonly code: string; readonly message: string }
  | {
      readonly type: 'feed';
      readonly state: Feed;
      readonly date: string | undefined;
      readonly reason: string | undefined;
    }
  | Update;

class Invalid extends Error {}

function fail(): never {
  throw new Invalid();
}

type Fields = Record<string, unknown>;

function object(value: unknown): Fields {
  return typeof value === 'object' && value !== null && !Array.isArray(value)
    ? (value as Fields)
    : fail();
}

function count(value: unknown): number {
  return typeof value === 'number' && Number.isSafeInteger(value) && value >= 0 ? value : fail();
}

function price(value: unknown): number {
  const found = count(value);
  return found <= 0xffff_ffff ? found : fail();
}

function text(value: unknown): string {
  return typeof value === 'string' ? value : fail();
}

function flag(value: unknown): boolean {
  return typeof value === 'boolean' ? value : fail();
}

function optional<T>(value: unknown, read: (value: unknown) => T): T | undefined {
  return value === null ? undefined : read(value);
}

function list<T>(value: unknown, read: (value: unknown) => T, most = Infinity): T[] {
  return Array.isArray(value) && value.length <= most ? value.map(read) : fail();
}

function date(value: unknown): string {
  const found = text(value);
  const real = /^\d{4}-\d{2}-\d{2}$/.test(found) && !Number.isNaN(Date.parse(found));
  return real ? found : fail();
}

function level(value: unknown): Level {
  if (!Array.isArray(value) || value.length !== 2) return fail();
  return { price: price(value[0]), shares: count(value[1]) };
}

function levels(value: unknown): Level[] {
  return list(value, level, DEPTH);
}

function speed(value: unknown): Speed {
  return SPEEDS.find((choice) => choice === value) ?? fail();
}

function trade(value: unknown): Trade {
  const fields = object(value);
  const taker = fields.taker;
  return {
    id: count(fields.id),
    time: count(fields.time),
    price: price(fields.price),
    shares: count(fields.shares),
    taker: taker === null ? undefined : taker === 'buy' || taker === 'sell' ? taker : fail(),
  };
}

function trades(value: unknown): Trade[] {
  return list(value, trade, SHOWN_TRADES);
}

function sample(value: unknown): WireSample {
  const fields = object(value);
  return {
    time: count(fields.time),
    bids: levels(fields.bids),
    asks: levels(fields.asks),
    last: optional(fields.last, price),
    bought: count(fields.bought),
    sold: count(fields.sold),
    hidden: count(fields.hidden),
  };
}

function ended(value: unknown): 'complete' | 'cut-off' | 'failed' {
  return value === 'complete' || value === 'cut-off' || value === 'failed' ? value : fail();
}

const FEEDS = ['connecting', 'catching-up', 'live', 'lost', 'broken'] as const;

function feed(value: unknown): Feed {
  return FEEDS.find((state) => state === value) ?? fail();
}

function message(fields: Fields): ServerMessage {
  switch (fields.type) {
    case 'hello':
      return { type: 'hello', date: optional(fields.date, date) };
    case 'instruments':
      return { type: 'instruments', symbols: list(fields.symbols, text) };
    case 'stock':
      return { type: 'stock', symbol: text(fields.symbol), trades: trades(fields.trades) };
    case 'error':
      return { type: 'error', code: text(fields.code), message: text(fields.message) };
    case 'feed':
      return {
        type: 'feed',
        state: feed(fields.state),
        date: optional(fields.date, date),
        reason: optional(fields.reason, text),
      };
    case 'update':
      return {
        type: 'update',
        time: count(fields.time),
        paused: flag(fields.paused),
        speed: speed(fields.speed),
        seeking: flag(fields.seeking),
        ended: optional(fields.ended, ended),
        faults: count(fields.faults),
        symbol: optional(fields.symbol, text),
        last: optional(fields.last, price),
        bids: levels(fields.bids),
        asks: levels(fields.asks),
        trades: trades(fields.trades),
        samples: list(fields.samples, sample, MOST_SAMPLES),
      };
    default:
      return fail();
  }
}

export function parseMessage(data: unknown): ServerMessage | undefined {
  try {
    const fields = object(JSON.parse(text(data)));
    return fields.v === VERSION ? message(fields) : undefined;
  } catch (error) {
    if (error instanceof Invalid || error instanceof SyntaxError) return undefined;
    throw error;
  }
}
