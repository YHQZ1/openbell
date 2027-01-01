import { describe, expect, it } from 'vitest';
import { createQuotes } from './quotes';
import { fakeClock, fakeSockets, settle } from './testKit';

const feed = (state: string) => ({ v: 1, type: 'feed', state, date: null, reason: null });
const instruments = { v: 1, type: 'instruments', symbols: ['BRASSOWL', 'QUILLFOX'] };
const update = (symbol: string, last: number | null) => ({
  v: 1,
  type: 'update',
  time: 1,
  paused: false,
  speed: 1,
  seeking: false,
  ended: null,
  faults: 0,
  symbol,
  last,
  bids: [],
  asks: [],
  trades: [],
  samples: [],
});

function ask(symbol = 'BRASSOWL') {
  const sockets = fakeSockets();
  const clock = fakeClock();
  let answer: number | undefined | 'waiting' = 'waiting';
  void createQuotes(sockets.connect, clock.delay)
    .price(symbol)
    .then((price) => {
      answer = price;
    });
  return { socket: sockets.latest(), clock, answer: () => answer };
}

describe('the latest price of a stock', () => {
  it('asks the market feed for it and hangs up', async () => {
    const { socket, answer } = ask();
    await socket.say(feed('live'));
    await socket.say(instruments);
    expect(socket.sent).toEqual(['{"v":1,"type":"select","symbol":"BRASSOWL"}']);
    await socket.say(update('QUILLFOX', 1));
    expect(answer()).toBe('waiting');
    await socket.say(update('BRASSOWL', 864_000));
    expect(answer()).toBe(864_000);
    expect(socket.closedByPage).toBe(true);
  });

  it('is not taken from a feed that is still catching up', async () => {
    const { socket, answer } = ask();
    await socket.say(feed('catching-up'));
    await socket.say(instruments);
    await socket.say(update('BRASSOWL', 1));
    expect(answer()).toBe('waiting');
    await socket.say(feed('live'));
    await socket.say(update('BRASSOWL', 2));
    expect(answer()).toBe(2);
  });

  it('is unknown for a stock the feed has not, a closed line and silence', async () => {
    const other = ask('NOPE');
    await other.socket.say(instruments);
    expect(other.answer()).toBeUndefined();

    const closed = ask();
    await closed.socket.drop();
    expect(closed.answer()).toBeUndefined();

    const silent = ask();
    await silent.clock.pass(2_999);
    expect(silent.answer()).toBe('waiting');
    await silent.clock.pass(1);
    await settle();
    expect(silent.answer()).toBeUndefined();
    expect(silent.socket.closedByPage).toBe(true);
  });
});
