export const DEPTH = 32;
export const STEP_MS = 250;
export const SAMPLE_MS = 500;
export const SPEEDS = [1, 10, 100] as const;
export const SHOWN_TRADES = 50;
export const HISTORY = 16_384;

export type Speed = (typeof SPEEDS)[number];
export type Side = 'buy' | 'sell';
export type Connection = 'connecting' | 'live' | 'disconnected';
export type Status = 'seeking' | 'playing' | 'finished' | 'cut-off' | 'failed';

export type Feed = 'connecting' | 'catching-up' | 'live' | 'lost' | 'broken';
export type Exchange = Feed | 'back';

export interface Instrument {
  readonly symbol: string;
  readonly name?: string;
  readonly previousClose?: number;
}

export interface Day {
  readonly start: number;
  readonly end: number;
}

export interface Level {
  readonly price: number;
  readonly shares: number;
}

export interface Book {
  readonly bids: readonly Level[];
  readonly asks: readonly Level[];
}

export interface Trade {
  readonly id: number;
  readonly time: number;
  readonly price: number;
  readonly shares: number;
  readonly taker: Side | undefined;
}

export type Ladder = Uint32Array;

export interface Sample {
  readonly time: number;
  readonly bids: Ladder;
  readonly asks: Ladder;
  readonly last: number | undefined;
  readonly bought: number;
  readonly sold: number;
  readonly hidden: number;
}

export interface History {
  readonly first: number;
  readonly end: number;
  at(index: number): Sample | undefined;
}

export interface MarketState {
  readonly connection: Connection;
  readonly exchange?: Exchange | undefined;
  readonly problem: string | undefined;
  readonly date: string | undefined;
  readonly instruments: readonly Instrument[];
  readonly symbol: string | undefined;
  readonly time: number | undefined;
  readonly paused: boolean;
  readonly speed: Speed;
  readonly status: Status;
  readonly faults: number;
  readonly lastPrice: number | undefined;
  readonly book: Book;
  readonly trades: readonly Trade[];
  readonly history: History;
}

export interface MarketSource {
  readonly kind: 'simulated' | 'recorded' | 'live';
  readonly day: Day | undefined;
  readonly read: () => MarketState;
  readonly subscribe: (listener: () => void) => () => void;
  readonly select: (symbol: string) => void;
  readonly setPaused: (paused: boolean) => void;
  readonly setSpeed: (speed: Speed) => void;
  readonly restart: () => void;
}
