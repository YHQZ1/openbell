import { describe, expect, it, vi } from 'vitest';
import {
  BACK_FOR_MS,
  createLiveSource,
  createReplaySource,
  FIRST_RETRY_MS,
  LONGEST_RETRY_MS,
  type SocketEvents,
} from './serviceSource';
import { levelsOf } from './ladder';

const hello = { type: 'hello', date: '2019-07-30' };
const listed = { type: 'instruments', symbols: ['AAPL', 'MSFT'] };

const trade = (id: number) => ({ id, time: id, price: 100 + id, shares: 1, taker: 'buy' });

function update(changes: object = {}) {
  return {
    type: 'update',
    time: 1_000,
    paused: false,
    speed: 1,
    seeking: false,
    ended: null,
    faults: 0,
    symbol: 'AAPL',
    last: 101,
    bids: [[100, 5]],
    asks: [[110, 6]],
    trades: [],
    samples: [],
    ...changes,
  };
}

const sample = {
  time: 500,
  bids: [[100, 5]],
  asks: [],
  last: null,
  bought: 1,
  sold: 2,
  hidden: 3,
};

function harness(create = createReplaySource) {
  const sockets: { events: SocketEvents; sent: unknown[]; closed: boolean }[] = [];
  const waits: { ms: number; run: () => void }[] = [];
  const source = create(
    (events) => {
      const socket = { events, sent: [] as unknown[], closed: false };
      sockets.push(socket);
      return {
        send: (text) => socket.sent.push(JSON.parse(text)),
        close: () => {
          socket.closed = true;
        },
      };
    },
    (ms, run) => waits.push({ ms, run }),
  );
  const latest = () => {
    const socket = sockets.at(-1);
    if (!socket) throw new Error('no socket');
    return socket;
  };
  const say = (...messages: object[]) => {
    for (const message of messages) {
      latest().events.message(JSON.stringify({ v: 1, ...message }));
    }
  };
  const sent = () => latest().sent.splice(0);
  const watching = () => {
    say(hello, listed);
    source.select('AAPL');
    say({ type: 'stock', symbol: 'AAPL', trades: [trade(2), trade(1)] });
    sent();
  };
  return { source, sockets, waits, latest, say, sent, watching };
}

const select = { v: 1, type: 'select', symbol: 'AAPL' };

describe('replay source', () => {
  it('shows nothing it has not been told', () => {
    const { source, sockets } = harness();
    expect(sockets).toHaveLength(1);
    expect(source.kind).toBe('recorded');
    expect(source.read()).toMatchObject({
      connection: 'connecting',
      date: undefined,
      instruments: [],
      symbol: undefined,
      time: undefined,
      lastPrice: undefined,
      book: { bids: [], asks: [] },
      trades: [],
    });
  });

  it('is live after the greeting and lists stocks without names or closes', () => {
    const { source, say, sent } = harness();
    say(hello, listed);
    expect(source.read()).toMatchObject({ connection: 'live', date: '2019-07-30' });
    expect(source.read().instruments).toEqual([{ symbol: 'AAPL' }, { symbol: 'MSFT' }]);
    expect(sent()).toEqual([]);
  });

  it('asks for a picked stock and fills the screen from the answers', () => {
    const { source, say, sent } = harness();
    say(hello, listed);
    source.select('AAPL');
    source.select('AAPL');
    expect(sent()).toEqual([select]);

    say({ type: 'stock', symbol: 'AAPL', trades: [trade(2), trade(1)] });
    say(update({ trades: [trade(3)], samples: [sample] }));

    const state = source.read();
    expect(state.time).toBe(1_000);
    expect(state.lastPrice).toBe(101);
    expect(state.book).toEqual({
      bids: [{ price: 100, shares: 5 }],
      asks: [{ price: 110, shares: 6 }],
    });
    expect(state.trades.map((t) => t.id)).toEqual([3, 2, 1]);
    expect(state.history.end).toBe(1);
    const stored = state.history.at(0);
    expect(stored && levelsOf(stored.bids)).toEqual([{ price: 100, shares: 5 }]);
    expect(stored).toMatchObject({ time: 500, bought: 1, sold: 2, hidden: 3 });
  });

  it('keeps only the newest fifty trades', () => {
    const { source, say, watching } = harness();
    watching();
    say(update({ trades: Array.from({ length: 49 }, (_, index) => trade(100 - index)) }));
    expect(source.read().trades).toHaveLength(50);
    expect(source.read().trades[0]?.id).toBe(100);
    expect(source.read().trades.at(-1)?.id).toBe(2);
  });

  it('forgets the old stock at once and ignores what is still on its way', () => {
    const { source, say, watching } = harness();
    watching();
    say(update({ samples: [sample] }));
    const before = source.read().history;

    source.select('MSFT');
    expect(source.read()).toMatchObject({
      symbol: 'MSFT',
      lastPrice: undefined,
      book: { bids: [], asks: [] },
      trades: [],
    });
    expect(source.read().history).not.toBe(before);
    expect(source.read().history.end).toBe(0);

    say(update({ time: 2_000, trades: [trade(9)], samples: [sample] }));
    say({ type: 'stock', symbol: 'AAPL', trades: [trade(9)] });
    expect(source.read()).toMatchObject({ time: 2_000, book: { bids: [] }, trades: [] });
    expect(source.read().history.end).toBe(0);
  });

  it('starts the history again after a restart', () => {
    const { source, say, sent, watching } = harness();
    watching();
    say(update({ samples: [sample] }));
    source.restart();
    expect(sent()).toEqual([{ v: 1, type: 'restart' }]);
    say({ type: 'stock', symbol: 'AAPL', trades: [] });
    expect(source.read().history.end).toBe(0);
    expect(source.read().trades).toEqual([]);
  });

  it('follows what the service says about time, pause and speed', () => {
    const { source, say, sent, watching } = harness();
    watching();
    source.setPaused(true);
    source.setSpeed(100);
    expect(sent()).toEqual([
      { v: 1, type: 'pause', paused: true },
      { v: 1, type: 'speed', speed: 100 },
    ]);
    expect(source.read()).toMatchObject({ paused: false, speed: 1 });
    say(update({ paused: true, speed: 100, faults: 4 }));
    expect(source.read()).toMatchObject({ paused: true, speed: 100, faults: 4 });
  });

  it.each([
    [{}, 'playing'],
    [{ seeking: true }, 'seeking'],
    [{ ended: 'complete' }, 'finished'],
    [{ ended: 'cut-off' }, 'cut-off'],
    [{ ended: 'failed' }, 'failed'],
  ])('reports %j as %s', (changes, status) => {
    const { source, say } = harness();
    say(hello, update(changes));
    expect(source.read().status).toBe(status);
  });

  it('shows an error from the service until the next stock arrives', () => {
    const { source, say, watching } = harness();
    watching();
    say({ type: 'error', code: 'unknown-symbol', message: 'no stock has that symbol' });
    expect(source.read().problem).toBe('no stock has that symbol');
    say({ type: 'stock', symbol: 'AAPL', trades: [] });
    expect(source.read().problem).toBeUndefined();
  });

  it('reconnects with a delay that grows up to a limit, and resets it once connected', () => {
    const { source, sockets, waits, latest, say } = harness();
    for (let attempt = 0; attempt < 7; attempt += 1) {
      latest().events.closed();
      expect(source.read().connection).toBe('disconnected');
      expect(sockets).toHaveLength(attempt + 1);
      waits.at(-1)?.run();
      expect(source.read().connection).toBe('connecting');
    }
    expect(waits.map((wait) => wait.ms)).toEqual([
      FIRST_RETRY_MS,
      1_000,
      2_000,
      4_000,
      8_000,
      LONGEST_RETRY_MS,
      LONGEST_RETRY_MS,
    ]);

    say(hello);
    latest().events.closed();
    expect(waits.at(-1)?.ms).toBe(FIRST_RETRY_MS);
  });

  it('asks again for the same stock, speed and pause after reconnecting', () => {
    const { source, waits, latest, say, sent, watching } = harness();
    watching();
    source.setSpeed(10);
    source.setPaused(true);
    say(update({ samples: [sample] }));
    latest().events.closed();
    expect(source.read().book.bids).toHaveLength(1);

    waits.at(-1)?.run();
    say(hello);
    expect(source.read().history.end).toBe(0);
    expect(source.read().instruments).toEqual([]);
    say(listed);
    say(listed);
    expect(sent()).toEqual([
      { v: 1, type: 'speed', speed: 10 },
      { v: 1, type: 'pause', paused: true },
      select,
    ]);
  });

  it('does not pause again after a restart', () => {
    const { source, waits, latest, say, sent, watching } = harness();
    watching();
    source.setPaused(true);
    source.restart();
    latest().events.closed();
    waits.at(-1)?.run();
    say(hello);
    expect(sent()).toEqual([]);
  });

  it('sends nothing while it is not connected', () => {
    const { source, latest } = harness();
    source.setSpeed(10);
    source.restart();
    expect(latest().sent).toEqual([]);
  });

  it('drops a connection that sends what it cannot read', () => {
    const { source, latest, waits, say } = harness();
    say(hello);
    const broken = latest();
    broken.events.message('{"v":1,"type":"update"}');

    expect(broken.closed).toBe(true);
    expect(source.read().connection).toBe('disconnected');
    expect(source.read().problem).toContain('cannot read');
    broken.events.closed();
    broken.events.message(JSON.stringify({ v: 1, ...hello }));
    expect(waits).toHaveLength(1);
    expect(source.read().connection).toBe('disconnected');
  });

  it('tells listeners about each change until they stop listening', () => {
    const { source, say } = harness();
    const listener = vi.fn();
    const stop = source.subscribe(listener);
    const before = source.read();
    say(hello);
    expect(listener).toHaveBeenCalled();
    expect(source.read()).not.toBe(before);
    stop();
    listener.mockClear();
    say(listed);
    expect(listener).not.toHaveBeenCalled();
  });
});

const exchange = (state: string, reason: string | null = null) => ({
  type: 'feed',
  state,
  date: '2027-01-02',
  reason,
});

describe('live source', () => {
  function watchingLive() {
    const found = harness(createLiveSource);
    found.say({ type: 'hello', date: null }, exchange('live'), listed);
    found.source.select('AAPL');
    found.say({ type: 'stock', symbol: 'AAPL', trades: [trade(1)] });
    found.say(update({ samples: [sample] }));
    found.sent();
    return found;
  }

  it('is a live market with no day to move through', () => {
    const { source, say } = harness(createLiveSource);
    expect(source.kind).toBe('live');
    expect(source.day).toBeUndefined();
    say({ type: 'hello', date: null });
    expect(source.read()).toMatchObject({ exchange: 'connecting', date: undefined });
    say(exchange('catching-up'));
    expect(source.read()).toMatchObject({ exchange: 'catching-up', date: '2027-01-02' });
    say(exchange('live'));
    expect(source.read().exchange).toBe('live');
  });

  it('is never paused, sped up or restarted', () => {
    const { source, sent, waits, latest, say } = watchingLive();
    source.setPaused(true);
    source.setSpeed(100);
    source.restart();
    expect(sent()).toEqual([]);
    latest().events.closed();
    waits.at(-1)?.run();
    say({ type: 'hello', date: null });
    expect(sent()).toEqual([]);
  });

  it('keeps the book while the exchange is away and says when it is back', () => {
    const { source, say, waits } = watchingLive();
    say(exchange('lost'));
    expect(source.read()).toMatchObject({ exchange: 'lost', lastPrice: 101 });
    expect(source.read().book.bids).toHaveLength(1);
    say(exchange('catching-up'));
    expect(waits).toHaveLength(0);
    say(exchange('live'));
    expect(source.read().exchange).toBe('back');
    expect(waits.map((wait) => wait.ms)).toEqual([BACK_FOR_MS]);
    waits[0]?.run();
    expect(source.read().exchange).toBe('live');
    say(exchange('live'));
    expect(source.read().exchange).toBe('live');
    expect(source.read().history.end).toBe(1);
  });

  it('is not moved to live by an old timer once the exchange is lost again', () => {
    const { source, say, waits } = watchingLive();
    say(exchange('lost'), exchange('live'), exchange('lost'));
    waits[0]?.run();
    expect(source.read().exchange).toBe('lost');
  });

  it('shows no book and no stocks once the feed cannot be trusted', () => {
    const { source, say } = watchingLive();
    say(exchange('broken', 'the log was replaced'));
    expect(source.read()).toMatchObject({
      exchange: 'broken',
      problem: 'the log was replaced',
      instruments: [],
      time: undefined,
      lastPrice: undefined,
      book: { bids: [], asks: [] },
      trades: [],
    });
    expect(source.read().history.end).toBe(0);
  });

  it('does not say the exchange is back after the service itself was restarted', () => {
    const { source, say, waits, latest } = watchingLive();
    say(exchange('lost'));
    latest().events.closed();
    waits.at(-1)?.run();
    say({ type: 'hello', date: null }, exchange('live'));
    expect(source.read().exchange).toBe('live');
  });

  it('is ignored by a replay', () => {
    const { source, say } = harness();
    say(hello, exchange('broken', 'nonsense'));
    expect(source.read().exchange).toBeUndefined();
    expect(source.read()).toMatchObject({ date: '2019-07-30', problem: undefined });
  });
});
