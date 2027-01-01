import type { Delay, Connect, Socket } from '../market/serviceSource';
import {
  failed,
  heard,
  newClick,
  newDay,
  open,
  reconciled,
  refused,
  replied,
  unanswered,
} from './clicks';
import type { Click } from './clicks';
import type { Http } from './http';
import { parseErrorCode, parseKey, parseLive, parseMe, parsePortfolio, parseReply } from './parse';
import type { ExchangeStatus, LiveMessage, Me, OrderRequest, Portfolio, Whose } from './types';

export const FIRST_RETRY_MS = 500;
export const LONGEST_RETRY_MS = 5_000;
export const COOLDOWN_MS = 600;
export const REFETCH_AFTER_MS = 300;
export const CANCEL_PATIENCE_MS = 5_000;
export const MOST_CLICKS = 20;
export const FAILURES_BEFORE_WARNING = 3;

export type Session =
  | { readonly kind: 'loading' }
  | { readonly kind: 'unreachable' }
  | { readonly kind: 'out'; readonly expired: boolean }
  | { readonly kind: 'in'; readonly me: Me };

export type Notice =
  { readonly code: string } | 'logout-failed' | 'cancel-unsure' | 'day-changed' | 'not-waiting';

export interface DeskState {
  readonly session: Session;
  readonly exchange: ExchangeStatus | undefined;
  readonly day: string | undefined;
  readonly online: boolean;
  readonly liveTrouble: boolean;
  readonly portfolio: Portfolio | undefined;
  readonly clicks: readonly Click[];
  readonly cooling: boolean;
  readonly cancelling: ReadonlySet<string>;
  readonly notice: Notice | undefined;
}

export interface NewKey {
  readonly username: string;
  readonly key: string;
}

export interface Desk {
  read(): DeskState;
  subscribe(listener: () => void): () => void;
  start(): void;
  place(order: OrderRequest): void;
  cancel(account: Whose, order: number): void;
  makeKey(): Promise<NewKey | { readonly failed: string | undefined }>;
  dropKey(): Promise<boolean>;
  logOut(): Promise<void>;
}

export interface DeskOptions {
  readonly http: Http;
  readonly connect: Connect;
  readonly delay: Delay;
  readonly clickId: () => string;
}

export function orderKey(account: Whose, number: number): string {
  return `${account}:${number}`;
}

const signedOut = {
  exchange: undefined,
  day: undefined,
  online: false,
  liveTrouble: false,
  portfolio: undefined,
  cooling: false,
  cancelling: new Set<string>(),
  notice: undefined,
} as const;

export function createDesk({ http, connect, delay, clickId }: DeskOptions): Desk {
  const listeners = new Set<() => void>();
  const sending = new Set<string>();
  const retrying = new Set<string>();
  let state: DeskState = { session: { kind: 'loading' }, clicks: [], ...signedOut };
  let epoch = 0;
  let socket: Socket | undefined;
  let meRetry = FIRST_RETRY_MS;
  let meWaiting = false;
  let silentDrops = 0;
  let fetching = false;
  let stale = false;

  function change(next: Partial<DeskState>): void {
    state = { ...state, ...next };
    for (const listener of listeners) listener();
  }

  function update(id: string, next: (click: Click) => Click): void {
    change({
      clicks: state.clicks.map((click) => (click.body.click === id ? next(click) : click)),
    });
  }

  function find(id: string): Click | undefined {
    return state.clicks.find((click) => click.body.click === id);
  }

  function leave(expired: boolean): void {
    epoch += 1;
    const old = socket;
    socket = undefined;
    old?.close();
    fetching = false;
    stale = false;
    sending.clear();
    retrying.clear();
    change({
      ...signedOut,
      session: { kind: 'out', expired },
      clicks: state.clicks.map((click) =>
        unanswered(click) || open(click) ? failed(click, 'logged-out') : click,
      ),
    });
  }

  function ended(): void {
    if (state.session.kind === 'in') leave(true);
  }

  function retryMe(): void {
    if (meWaiting) return;
    meWaiting = true;
    delay(meRetry, () => {
      meWaiting = false;
      void loadMe();
    });
    meRetry = Math.min(meRetry * 2, LONGEST_RETRY_MS);
  }

  async function loadMe(): Promise<void> {
    const asked = epoch;
    const answer = await http('GET', '/api/me');
    if (asked !== epoch) return;
    if (answer?.status === 401) {
      leave(state.session.kind === 'in');
      return;
    }
    const me = answer?.status === 200 ? parseMe(answer.body) : undefined;
    if (!me) {
      if (state.session.kind !== 'in') change({ session: { kind: 'unreachable' } });
      retryMe();
      return;
    }
    const first = state.session.kind !== 'in';
    change({ session: { kind: 'in', me } });
    if (first) {
      change({ clicks: [] });
      turn(me.exchange, me.day);
      void refetch();
    }
    if (!socket) openLive();
  }

  function openLive(): void {
    let greeted = false;
    const mine: Socket = connect({
      message(data) {
        if (socket !== mine) return;
        const message = parseLive(data);
        if (!message) return;
        if (!greeted) {
          greeted = true;
          silentDrops = 0;
          meRetry = FIRST_RETRY_MS;
          change({ online: true, liveTrouble: false, cancelling: new Set() });
          receive(message);
          resend();
          void refetch();
          return;
        }
        receive(message);
      },
      closed() {
        if (socket !== mine) return;
        socket = undefined;
        if (!greeted) silentDrops += 1;
        change({ online: false, liveTrouble: silentDrops >= FAILURES_BEFORE_WARNING });
        retryMe();
      },
    });
    socket = mine;
  }

  function turn(exchange: ExchangeStatus, day: string | undefined): void {
    const newer = day !== undefined && state.day !== undefined && day !== state.day;
    change({
      exchange,
      day: day ?? state.day,
      ...(newer
        ? { clicks: state.clicks.map((click) => newDay(click, day)), cancelling: new Set() }
        : {}),
    });
  }

  function receive(message: LiveMessage): void {
    switch (message.type) {
      case 'exchange': {
        const back = message.status === 'ready' && state.exchange !== 'ready';
        const today = state.day;
        turn(message.status, message.day);
        if (back || state.day !== today) void refetch();
        break;
      }
      case 'order': {
        if (message.account === 'browser' && message.click !== undefined) {
          update(message.click, (click) => heard(click, message));
        }
        const done = message.order?.state === 'done' || message.what === 'rejected';
        if (done) forget(orderKey(message.account, message.number));
        void refetch();
        break;
      }
      case 'not_confirmed': {
        const click = find(message.click);
        if (click && unanswered(click)) {
          update(message.click, (old) => refused(old, 'not_confirmed'));
          void send(message.click);
        }
        break;
      }
      case 'refresh':
        resend();
        void refetch();
        break;
    }
  }

  function resend(): void {
    for (const click of state.clicks) {
      if (unanswered(click)) void send(click.body.click);
    }
  }

  function retryLater(id: string, wait: number): void {
    if (retrying.has(id)) return;
    retrying.add(id);
    const asked = epoch;
    delay(wait, () => {
      if (asked !== epoch) return;
      retrying.delete(id);
      if (find(id)?.phase === 'resending') {
        void send(id, Math.min(wait * 2, LONGEST_RETRY_MS));
      }
    });
  }

  async function send(id: string, wait = FIRST_RETRY_MS): Promise<void> {
    const click = find(id);
    if (!click || !unanswered(click) || sending.has(id)) return;
    sending.add(id);
    const asked = epoch;
    const answer = await http('POST', '/api/orders', click.body);
    if (asked !== epoch) return;
    sending.delete(id);
    if (answer?.status === 401) {
      ended();
      return;
    }
    const reply = answer && answer.status < 300 ? parseReply(answer.body) : undefined;
    update(id, (old) => {
      if (!unanswered(old)) return old;
      return reply ? replied(old, reply) : refused(old, parseErrorCode(answer?.body));
    });
    const after = find(id);
    if (after?.phase === 'resending') retryLater(id, wait);
    if (after?.problem === 'day-changed-unsent') void loadMe();
    if (after && !unanswered(after)) void refetch();
  }

  async function refetch(): Promise<void> {
    if (state.session.kind !== 'in') return;
    if (fetching) {
      stale = true;
      return;
    }
    fetching = true;
    const asked = epoch;
    const openBefore = new Set(state.clicks.filter(open).map((click) => click.body.click));
    const answer = await http('GET', '/api/portfolio');
    if (asked !== epoch) return;
    if (answer?.status === 401) {
      ended();
      return;
    }
    const portfolio = answer?.status === 200 ? parsePortfolio(answer.body) : undefined;
    if (portfolio) {
      const waiting = (account: Whose) =>
        portfolio[account]?.orders.map((order) => orderKey(account, order.number)) ?? [];
      const still = new Set([...waiting('browser'), ...waiting('bot')]);
      change({
        portfolio,
        cancelling: new Set([...state.cancelling].filter((key) => still.has(key))),
        clicks: state.clicks.map((click) =>
          openBefore.has(click.body.click) ? reconciled(click, portfolio) : click,
        ),
      });
    } else {
      stale = true;
    }
    delay(portfolio ? REFETCH_AFTER_MS : LONGEST_RETRY_MS, () => {
      if (asked !== epoch) return;
      fetching = false;
      if (!stale) return;
      stale = false;
      void refetch();
    });
  }

  function forget(key: string): void {
    if (!state.cancelling.has(key)) return;
    change({ cancelling: new Set([...state.cancelling].filter((other) => other !== key)) });
  }

  async function sendCancel(account: Whose, order: number, day: string): Promise<void> {
    const key = orderKey(account, order);
    const asked = epoch;
    const answer = await http('POST', '/api/cancel', { day, account, order });
    if (asked !== epoch) return;
    if (answer?.status === 401) {
      ended();
      return;
    }
    const reply = answer && answer.status < 300 ? parseReply(answer.body) : undefined;
    if (reply?.status === 'sent') {
      delay(CANCEL_PATIENCE_MS, () => {
        if (asked !== epoch || !state.cancelling.has(key)) return;
        forget(key);
        void refetch();
      });
      return;
    }
    forget(key);
    if (reply?.status === 'not_waiting') {
      change({ notice: 'not-waiting' });
    } else {
      const code = parseErrorCode(answer?.body);
      if (code === 'old_day') {
        change({ notice: 'day-changed' });
        void loadMe();
      } else {
        const unsure = code === undefined || code === 'not_confirmed';
        change({ notice: unsure ? 'cancel-unsure' : { code } });
      }
    }
    void refetch();
  }

  return {
    read: () => state,
    subscribe(listener) {
      listeners.add(listener);
      return () => {
        listeners.delete(listener);
      };
    },
    start() {
      void loadMe();
    },
    place(order) {
      const { session, day, cooling, clicks } = state;
      if (session.kind !== 'in' || day === undefined || cooling || clicks.some(unanswered)) return;
      const click = newClick({ click: clickId(), day, ...order });
      change({
        clicks: [click, ...clicks].slice(0, MOST_CLICKS),
        cooling: true,
        notice: undefined,
      });
      const asked = epoch;
      delay(COOLDOWN_MS, () => {
        if (asked === epoch) change({ cooling: false });
      });
      void send(click.body.click);
    },
    cancel(account, order) {
      const key = orderKey(account, order);
      const { session, day, cancelling } = state;
      if (session.kind !== 'in' || day === undefined || cancelling.has(key)) return;
      change({ cancelling: new Set([...cancelling, key]), notice: undefined });
      void sendCancel(account, order, day);
    },
    async makeKey() {
      const answer = await http('POST', '/api/key');
      if (answer?.status === 401) ended();
      const made = answer?.status === 201 ? parseKey(answer.body) : undefined;
      if (!made) return { failed: parseErrorCode(answer?.body) };
      void loadMe();
      return made;
    },
    async dropKey() {
      const answer = await http('DELETE', '/api/key');
      if (answer?.status === 401) ended();
      if (answer?.status !== 204) {
        change({ notice: { code: parseErrorCode(answer?.body) ?? 'broken' } });
        return false;
      }
      void loadMe();
      return true;
    },
    async logOut() {
      const answer = await http('POST', '/auth/logout');
      if (answer?.status === 204 || answer?.status === 401) leave(false);
      else change({ notice: 'logout-failed' });
    },
  };
}
