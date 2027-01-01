import { describe, expect, it } from 'vitest';
import type { MarketState } from '../market/types';
import { badge, connectionText, dateText, isOver, notice } from './status';

const state: MarketState = {
  connection: 'live',
  problem: undefined,
  date: '2019-07-30',
  instruments: [],
  symbol: undefined,
  time: 0,
  paused: false,
  speed: 1,
  status: 'playing',
  faults: 0,
  lastPrice: undefined,
  book: { bids: [], asks: [] },
  trades: [],
  history: { first: 0, end: 0, at: () => undefined },
};

const recorded = (changes: Partial<MarketState>) => notice({ ...state, ...changes }, 'recorded');

describe('what the screen says about the data', () => {
  it('never calls recorded data simulated', () => {
    expect(badge('recorded')).toBe('Nasdaq replay');
    expect(badge('simulated')).toBe('Simulated data');
  });

  it('shows the date of the file, or that there is none', () => {
    expect(dateText('2019-07-30')).toBe('Tue, 30 Jul 2019');
    expect(dateText(undefined)).toBe('date unknown');
  });

  it('names each connection state', () => {
    expect((['connecting', 'live', 'disconnected'] as const).map(connectionText)).toEqual([
      'Connecting…',
      'Live',
      'Disconnected',
    ]);
  });

  it('knows when playing is over', () => {
    expect(
      (['seeking', 'playing', 'finished', 'cut-off', 'failed'] as const).filter(isOver),
    ).toEqual(['finished', 'cut-off', 'failed']);
  });

  it('says how a recording ended and what is wrong', () => {
    expect(recorded({})).toBe('');
    expect(recorded({ status: 'seeking' })).toContain('Reading ahead');
    expect(recorded({ status: 'finished' })).toBe('End of the recording');
    expect(recorded({ status: 'cut-off' })).toBe('The file is cut off here');
    expect(recorded({ status: 'failed' })).toBe('The file could not be read');
    expect(recorded({ status: 'cut-off', faults: 1_200 })).toBe(
      'The file is cut off here · 1,200 messages did not fit, so the book may be wrong',
    );
    expect(recorded({ problem: 'no stock has that symbol' })).toBe('no stock has that symbol');
  });

  it('explains why nothing moves without a connection', () => {
    expect(recorded({ connection: 'disconnected', status: 'finished' })).toBe(
      'Waiting for the market data service',
    );
    expect(recorded({ connection: 'connecting', problem: 'too many viewers' })).toBe(
      'too many viewers',
    );
    expect(notice({ ...state, status: 'finished' }, 'simulated')).toBe('');
  });
});
