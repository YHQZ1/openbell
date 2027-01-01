import { describe, expect, it } from 'vitest';
import { parseErrorCode, parseKey, parseLive, parseMe, parsePortfolio, parseReply } from './parse';
import { account, event, ME, order, portfolio } from './testKit';

const live = (message: unknown) => parseLive(JSON.stringify(message));

describe("reading the web service's answers", () => {
  it('reads who is logged in', () => {
    expect(parseMe(ME)).toEqual({
      username: 'asha',
      exchange: 'ready',
      day: 'OB20270102',
      browserAccount: 1000,
      botAccount: 1001,
      key: false,
    });
    expect(parseMe({ ...ME, day: null, bot_account: null })).toMatchObject({
      day: undefined,
      botAccount: undefined,
    });
  });

  it('reads a portfolio with money as whole numbers', () => {
    const found = parsePortfolio(
      portfolio({
        browser: account({
          cash_set_aside: 4_000_000,
          shares: [{ symbol: 'BRASSOWL', shares: 3, set_aside: 1 }],
          orders: [order()],
          trades: [{ order: 1, symbol: 'BRASSOWL', side: 'sell', shares: 2, price: 7, time: 9 }],
        }),
        bot: null,
      }),
    );
    expect(found?.bot).toBeUndefined();
    expect(found?.browser).toMatchObject({
      cash: 1_000_000_000,
      cashSetAside: 4_000_000,
      shares: [{ symbol: 'BRASSOWL', shares: 3, setAside: 1 }],
      trades: [{ side: 'sell', price: 7 }],
    });
  });

  it.each([
    ['a fraction of money', account({ cash: 1.5 })],
    ['money as text', account({ cash: '1' })],
    ['money below zero', account({ cash: -1 })],
    ['a number too big to be exact', account({ cash: 2 ** 53 })],
    ['an unknown side', account({ orders: [order({ side: 'hold' })] })],
  ])('refuses %s', (_, browser) => {
    expect(parsePortfolio(portfolio({ browser }))).toBeUndefined();
  });

  it('refuses what is not a portfolio, a login or a reply at all', () => {
    for (const parse of [parseMe, parsePortfolio, parseReply, parseKey, parseErrorCode]) {
      for (const value of [undefined, null, 'x', [], {}]) expect(parse(value)).toBeUndefined();
    }
  });

  it('reads every kind of live message', () => {
    expect(live({ type: 'exchange', status: 'catching_up', day: null })).toEqual({
      type: 'exchange',
      status: 'catching_up',
      day: undefined,
    });
    expect(live({ type: 'refresh' })).toEqual({ type: 'refresh' });
    expect(live({ type: 'not_confirmed', click: 'a' })).toEqual({
      type: 'not_confirmed',
      click: 'a',
    });
    expect(live(event('replaced'))).toMatchObject({ what: 'replaced' });
    expect(live(event('filled', { shares: 1, price: 2 }))).toMatchObject({ shares: 1, price: 2 });
    expect(live(event('cancelled', { shares: 1, reason: 'asked' }))).toMatchObject({
      reason: 'asked',
    });
    expect(live(event('rejected', { reason: 'other', click: null, order: null }))).toMatchObject({
      click: undefined,
      order: undefined,
    });
  });

  it('drops a live message it does not understand', () => {
    expect(parseLive('not json')).toBeUndefined();
    expect(parseLive(new ArrayBuffer(1))).toBeUndefined();
    expect(live({ type: 'other' })).toBeUndefined();
    expect(live(event('exploded'))).toBeUndefined();
    expect(live(event('cancelled', { shares: 1, reason: 'because' }))).toBeUndefined();
  });
});
