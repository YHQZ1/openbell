import { describe, expect, it } from 'vitest';
import examples from '../../../bins/marketdata/tests/messages.json';
import { parseMessage } from './wire';

const parse = (value: unknown) => parseMessage(JSON.stringify(value));

const update = {
  v: 1,
  type: 'update',
  time: 1,
  paused: false,
  speed: 1,
  seeking: false,
  ended: null,
  faults: 0,
  symbol: 'AAPL',
  last: null,
  bids: [[100, 5]],
  asks: [],
  trades: [],
  samples: [],
};

const sample = {
  time: 1,
  bids: [],
  asks: [],
  last: null,
  bought: 0,
  sold: 0,
  hidden: 0,
};

const trade = { id: 1, time: 1, price: 1, shares: 1, taker: null };

describe('messages from the service', () => {
  it('reads every example the service is tested against', () => {
    const read = examples.map(parse);
    expect(read.map((message) => message?.type)).toEqual(examples.map((example) => example.type));
    expect(read[1]).toEqual({ type: 'hello', date: undefined });
    expect(read[3]).toEqual({
      type: 'stock',
      symbol: 'AAPL',
      trades: [
        { id: 2, time: 14_400_800, price: 2_000_000, shares: 7, taker: undefined },
        { id: 1, time: 14_400_200, price: 1_999_900, shares: 40, taker: 'sell' },
      ],
    });
    expect(read[4]).toEqual({
      type: 'update',
      time: 14_401_000,
      paused: false,
      speed: 10,
      seeking: false,
      ended: undefined,
      faults: 0,
      symbol: 'AAPL',
      last: 2_000_000,
      bids: [{ price: 1_999_900, shares: 60 }],
      asks: [{ price: 2_000_100, shares: 300 }],
      trades: [{ id: 3, time: 14_400_900, price: 2_000_100, shares: 10, taker: 'buy' }],
      samples: [
        {
          time: 14_401_000,
          bids: [{ price: 1_999_900, shares: 60 }],
          asks: [],
          last: undefined,
          bought: 10,
          sold: 40,
          hidden: 7,
        },
      ],
    });
    expect(read[5]).toMatchObject({ ended: 'cut-off', seeking: true, symbol: undefined });
    expect(read[7]).toEqual({
      type: 'feed',
      state: 'catching-up',
      date: '2027-01-01',
      reason: undefined,
    });
    expect(read[8]).toMatchObject({ state: 'broken', reason: 'the log was replaced' });
  });

  it('refuses what is not a version 1 message', () => {
    for (const data of ['', 'nonsense', '[]', 'null', '5', new ArrayBuffer(1), undefined]) {
      expect(parseMessage(data)).toBeUndefined();
    }
    expect(parse(update)).toBeDefined();
    expect(parse({ ...update, v: 2 })).toBeUndefined();
    expect(parse({ ...update, type: 'order' })).toBeUndefined();
  });

  it.each([
    ['time', -1],
    ['time', 1.5],
    ['time', '1'],
    ['time', 2 ** 53],
    ['paused', 0],
    ['speed', 2],
    ['seeking', null],
    ['ended', 'done'],
    ['faults', null],
    ['symbol', 5],
    ['last', -1],
    ['last', 2 ** 32],
    ['bids', {}],
    ['bids', [[100]]],
    ['bids', [[100, -5]]],
    ['bids', [[2 ** 32, 5]]],
    ['bids', Array.from({ length: 33 }, () => [1, 1])],
    ['asks', [null]],
    ['trades', [{ ...trade, taker: 'hold' }]],
    ['trades', [{ ...trade, price: null }]],
    ['trades', Array.from({ length: 51 }, () => trade)],
    ['samples', [{ ...sample, bought: undefined }]],
    ['samples', [{ ...sample, bids: [[1]] }]],
    ['samples', Array.from({ length: 4_097 }, () => sample)],
  ])('refuses an update whose %s is %j', (field, value) => {
    expect(parse({ ...update, [field]: value })).toBeUndefined();
  });

  it('refuses a missing field and bad fields in the other messages', () => {
    for (const field of Object.keys(update)) {
      expect(parse({ ...update, [field]: undefined }), field).toBeUndefined();
    }
    expect(parse({ v: 1, type: 'hello', date: 'tomorrow' })).toBeUndefined();
    expect(parse({ v: 1, type: 'hello', date: '2019-13-40' })).toBeUndefined();
    expect(parse({ v: 1, type: 'instruments', symbols: [1] })).toBeUndefined();
    expect(parse({ v: 1, type: 'stock', symbol: 'A', trades: [1] })).toBeUndefined();
    expect(parse({ v: 1, type: 'error', code: 'busy' })).toBeUndefined();
    const feed = { v: 1, type: 'feed', state: 'lost', date: null, reason: null };
    expect(parse(feed)).toBeDefined();
    for (const wrong of [{ state: 'gone' }, { date: 'today' }, { reason: 5 }]) {
      expect(parse({ ...feed, ...wrong }), JSON.stringify(wrong)).toBeUndefined();
    }
  });
});
