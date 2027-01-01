export const TICK = 100;
export const DEPTH = 32;
export const STEP_MS = 250;
export const SAMPLE_MS = 500;
export const SPEEDS = [1, 10, 100] as const;

export type Speed = (typeof SPEEDS)[number];
export type Side = 'buy' | 'sell';

export interface Instrument {
  readonly symbol: string;
  readonly name: string;
  readonly previousClose: number;
}

export interface Session {
  readonly date: string;
  readonly open: number;
  readonly close: number;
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
  readonly taker: Side;
}

export interface Sample {
  readonly time: number;
  readonly bid: number;
  readonly ask: number;
  readonly last: number;
  readonly bought: number;
  readonly sold: number;
  readonly bidShares: Int32Array;
  readonly askShares: Int32Array;
}

export interface History {
  readonly first: number;
  readonly end: number;
  at(index: number): Sample | undefined;
}

export interface MarketState {
  readonly symbol: string;
  readonly time: number;
  readonly paused: boolean;
  readonly speed: Speed;
  readonly lastPrice: number;
  readonly book: Book;
  readonly trades: readonly Trade[];
  readonly history: History;
}

export interface MarketSource {
  readonly instruments: readonly Instrument[];
  readonly session: Session;
  readonly read: () => MarketState;
  readonly subscribe: (listener: () => void) => () => void;
  readonly select: (symbol: string) => void;
  readonly setPaused: (paused: boolean) => void;
  readonly setSpeed: (speed: Speed) => void;
  readonly restart: () => void;
}
