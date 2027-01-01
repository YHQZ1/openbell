import type { Connect, Delay, SocketEvents } from '../market/serviceSource';
import { createDesk } from './desk';
import type { Answer, Http } from './http';

export interface Request {
  readonly method: string;
  readonly path: string;
  readonly body: unknown;
  answer(status: number | undefined, body?: unknown): Promise<void>;
}

export interface FakeSocket extends SocketEvents {
  readonly sent: string[];
  closedByPage: boolean;
  say(message: unknown): Promise<void>;
  drop(): Promise<void>;
}

export const settle = async () => {
  for (let turn = 0; turn < 10; turn += 1) await Promise.resolve();
};

export function fakeClock() {
  let now = 0;
  let waiting: { at: number; run: () => void }[] = [];
  const delay: Delay = (ms, run) => {
    waiting.push({ at: now + ms, run });
  };
  const pass = async (ms: number) => {
    const end = now + ms;
    await settle();
    for (;;) {
      waiting.sort((a, b) => a.at - b.at);
      const next = waiting[0];
      if (!next || next.at > end) break;
      waiting = waiting.slice(1);
      now = next.at;
      next.run();
      await settle();
    }
    now = end;
  };
  return { delay, pass };
}

export function fakeHttp() {
  const requests: Request[] = [];
  const open: Request[] = [];
  const http: Http = (method, path, body) =>
    new Promise<Answer | undefined>((resolve) => {
      const request: Request = {
        method,
        path,
        body,
        async answer(status, answered) {
          open.splice(open.indexOf(request), 1);
          resolve(status === undefined ? undefined : { status, body: answered });
          await settle();
        },
      };
      requests.push(request);
      open.push(request);
    });
  const of = (path: string) => requests.filter((request) => request.path === path);
  const pending = (path: string) => {
    const found = open.find((request) => request.path === path);
    if (!found) throw new Error(`no request waiting for ${path}`);
    return found;
  };
  const waiting = (path: string) => open.filter((request) => request.path === path).length;
  return { http, requests, of, pending, waiting };
}

export function fakeSockets() {
  const sockets: FakeSocket[] = [];
  const connect: Connect = (events) => {
    const socket: FakeSocket = {
      ...events,
      sent: [],
      closedByPage: false,
      async say(message) {
        events.message(JSON.stringify(message));
        await settle();
      },
      async drop() {
        events.closed();
        await settle();
      },
    };
    sockets.push(socket);
    return {
      send(text) {
        socket.sent.push(text);
      },
      close() {
        socket.closedByPage = true;
      },
    };
  };
  const latest = () => {
    const socket = sockets.at(-1);
    if (!socket) throw new Error('no socket was opened');
    return socket;
  };
  return { connect, sockets, latest };
}

export const ME = {
  username: 'asha',
  exchange: 'ready',
  day: 'OB20270102',
  browser_account: 1000,
  bot_account: 1001,
  key: false,
};

export const account = (changes: Record<string, unknown> = {}) => ({
  account: 1000,
  cash: 1_000_000_000,
  cash_set_aside: 0,
  shares: [],
  orders: [],
  trades: [],
  ...changes,
});

export const portfolio = (changes: Record<string, unknown> = {}) => ({
  exchange: 'ready',
  day: 'OB20270102',
  browser: account(),
  bot: account({ account: 1001 }),
  ...changes,
});

export const order = (changes: Record<string, unknown> = {}) => ({
  number: 1,
  symbol: 'BRASSOWL',
  side: 'buy',
  price: 907_200,
  shares: 30,
  open: 30,
  filled: 0,
  state: 'waiting',
  ...changes,
});

export const event = (what: string, changes: Record<string, unknown> = {}) => ({
  type: 'order',
  account: 'browser',
  number: 1,
  click: 'click000000001',
  order: order(),
  what,
  ...changes,
});

export const HELLO = { type: 'exchange', status: 'ready', day: 'OB20270102' };

export function testDesk() {
  const server = fakeHttp();
  const live = fakeSockets();
  const clock = fakeClock();
  let clicks = 0;
  const desk = createDesk({
    http: server.http,
    connect: live.connect,
    delay: clock.delay,
    clickId: () => `click${String((clicks += 1)).padStart(9, '0')}`,
  });

  async function logIn(me: Record<string, unknown> = ME, held: unknown = portfolio()) {
    desk.start();
    await server.pending('/api/me').answer(200, me);
    await server.pending('/api/portfolio').answer(200, held);
    await live.latest().say({ type: 'exchange', status: me.exchange, day: me.day });
    await clock.pass(300);
    if (server.waiting('/api/portfolio') > 0) {
      await server.pending('/api/portfolio').answer(200, held);
    }
    await clock.pass(300);
  }

  return { desk, server, live, clock, logIn };
}
