import { describe, expect, it } from 'vitest';
import type { MarketState } from '../market/types';
import {
  badge,
  dateText,
  indicator,
  isOver,
  isStale,
  nameText,
  notice,
  quote,
  timeZone,
} from './status';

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
    const service = (['connecting', 'live', 'disconnected'] as const).map((connection) =>
      indicator(connection, undefined),
    );
    expect(service).toEqual([
      { tone: 'connecting', text: 'Connecting…' },
      { tone: 'live', text: 'Live' },
      { tone: 'disconnected', text: 'Disconnected' },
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

describe('the quote at the top', () => {
  it('shows what is missing as missing', () => {
    const nothing = {
      ...state,
      symbol: 'AAPL',
      time: undefined,
      instruments: [{ symbol: 'AAPL' }],
    };
    expect(quote(nothing)).toEqual({
      price: '—',
      change: 'no previous close',
      known: false,
      clock: '—',
    });
    expect(quote({ ...nothing, lastPrice: 5, time: 14_400_000 })).toMatchObject({
      price: '0.0005',
      change: 'no previous close',
      clock: '04:00:00',
    });
  });

  it('measures the change from the previous close when there is one', () => {
    const known = {
      ...state,
      symbol: 'QNCE',
      instruments: [{ symbol: 'QNCE', previousClose: 100_000 }],
    };
    expect(quote(known)).toMatchObject({ price: '—', change: '—', known: true });
    expect(quote({ ...known, lastPrice: 101_000 }).change).toBe('▲ +0.10 (1.00%)');
  });
});

describe('what the screen says about the live exchange', () => {
  const live = (changes: Partial<MarketState>) => ({ ...state, ...changes });

  it.each([
    ['connecting', 'connecting', 'Reaching the exchange…', 'Waiting for the exchange'],
    [
      'catching-up',
      'connecting',
      'Catching up…',
      'Reading what the exchange has already published',
    ],
    ['live', 'live', 'Live', ''],
    ['back', 'live', 'Live', 'The exchange is back'],
    [
      'lost',
      'disconnected',
      'Exchange lost',
      'Lost the connection to the exchange. This is the last book received',
    ],
    ['broken', 'disconnected', 'Feed stopped', ''],
  ] as const)('while %s', (exchange, tone, text, said) => {
    expect(indicator('live', exchange)).toEqual({ tone, text });
    expect(notice(live({ exchange }), 'live')).toBe(said);
    expect(isStale(live({ exchange }))).toBe(!['live', 'back'].includes(exchange));
  });

  it('gives the reason the feed stopped, and counts messages that did not fit', () => {
    expect(notice(live({ exchange: 'broken', problem: 'the log was replaced' }), 'live')).toBe(
      'the log was replaced',
    );
    expect(notice(live({ exchange: 'live', faults: 2 }), 'live')).toContain('2 messages');
    expect(notice(live({ exchange: 'live', status: 'finished' }), 'live')).toBe('');
  });

  it('puts a lost market data service before anything about the exchange', () => {
    const gone = live({ connection: 'disconnected', exchange: 'live' });
    expect(indicator(gone.connection, gone.exchange).text).toBe('Disconnected');
    expect(notice(gone, 'live')).toBe('Waiting for the market data service');
    expect(isStale(gone)).toBe(true);
  });

  it('dims nothing before there is anything to dim, or without an exchange', () => {
    expect(isStale(live({ exchange: 'connecting', time: undefined }))).toBe(false);
    expect(isStale(live({ connection: 'disconnected' }))).toBe(false);
  });

  it('is named as our own, in its own time zone, with invented stocks', () => {
    expect(badge('live')).toBe('Openbell exchange');
    expect(timeZone('live')).toBe('UTC');
    expect(timeZone('recorded')).toBe('New York');
    expect(nameText('live', 'QUILLFOX')).toBe('made-up company');
    expect(nameText('recorded', 'AAPL')).toBe('no name in file');
    expect(nameText('live', undefined)).toBe('');
  });
});
