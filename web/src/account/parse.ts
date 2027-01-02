import type {
  Account,
  CancelReason,
  ExchangeStatus,
  Holding,
  LiveMessage,
  Me,
  OrderEvent,
  OrderInfo,
  PastTrade,
  Portfolio,
  RejectReason,
} from './types';

class Invalid extends Error {}

function fail(): never {
  throw new Invalid();
}

type Fields = Record<string, unknown>;

function object(value: unknown): Fields {
  return typeof value === 'object' && value !== null && !Array.isArray(value)
    ? (value as Fields)
    : fail();
}

function count(value: unknown): number {
  return typeof value === 'number' && Number.isSafeInteger(value) && value >= 0 ? value : fail();
}

function text(value: unknown): string {
  return typeof value === 'string' ? value : fail();
}

function flag(value: unknown): boolean {
  return typeof value === 'boolean' ? value : fail();
}

function optional<T>(value: unknown, read: (value: unknown) => T): T | undefined {
  return value === null || value === undefined ? undefined : read(value);
}

function list<T>(value: unknown, read: (value: unknown) => T): T[] {
  return Array.isArray(value) ? value.map(read) : fail();
}

function one<const T extends string>(choices: readonly T[]) {
  return (value: unknown): T => choices.find((choice) => choice === value) ?? fail();
}

const status = one<ExchangeStatus>(['away', 'catching_up', 'ready']);
const side = one(['buy', 'sell']);
const whose = one(['browser', 'bot']);
const rejection = one<RejectReason>([
  'market_closed',
  'invalid_quantity',
  'unknown_stock',
  'invalid_price',
  'not_enough_money_or_shares',
  'other',
]);
const cancellation = one<CancelReason>([
  'market_closed',
  'nothing_left_to_trade',
  'would_trade_with_yourself',
  'asked',
]);

function order(value: unknown): OrderInfo {
  const fields = object(value);
  return {
    number: count(fields.number),
    symbol: text(fields.symbol),
    side: side(fields.side),
    price: count(fields.price),
    shares: count(fields.shares),
    open: count(fields.open),
    filled: count(fields.filled),
    state: one(['waiting', 'done'])(fields.state),
  };
}

function holding(value: unknown): Holding {
  const fields = object(value);
  return {
    symbol: text(fields.symbol),
    shares: count(fields.shares),
    setAside: count(fields.set_aside),
  };
}

function trade(value: unknown): PastTrade {
  const fields = object(value);
  return {
    order: count(fields.order),
    symbol: text(fields.symbol),
    side: side(fields.side),
    shares: count(fields.shares),
    price: count(fields.price),
    time: count(fields.time),
  };
}

function account(value: unknown): Account {
  const fields = object(value);
  return {
    account: count(fields.account),
    cash: count(fields.cash),
    cashSetAside: count(fields.cash_set_aside),
    shares: list(fields.shares, holding),
    orders: list(fields.orders, order),
    trades: list(fields.trades, trade),
  };
}

function orderEvent(fields: Fields): OrderEvent {
  const base = {
    type: 'order' as const,
    account: whose(fields.account),
    number: count(fields.number),
    click: optional(fields.click, text),
    order: optional(fields.order, order),
  };
  const what = one(['accepted', 'replaced', 'filled', 'cancelled', 'rejected'])(fields.what);
  switch (what) {
    case 'accepted':
    case 'replaced':
      return { ...base, what };
    case 'filled':
      return { ...base, what, shares: count(fields.shares), price: count(fields.price) };
    case 'cancelled':
      return { ...base, what, shares: count(fields.shares), reason: cancellation(fields.reason) };
    case 'rejected':
      return { ...base, what, reason: rejection(fields.reason) };
  }
}

function orNothing<T>(read: () => T): T | undefined {
  try {
    return read();
  } catch (error) {
    if (error instanceof Invalid || error instanceof SyntaxError) return undefined;
    throw error;
  }
}

export function parseMe(value: unknown): Me | undefined {
  return orNothing(() => {
    const fields = object(value);
    return {
      username: text(fields.username),
      exchange: status(fields.exchange),
      day: optional(fields.day, text),
      browserAccount: count(fields.browser_account),
      botAccount: optional(fields.bot_account, count),
      key: flag(fields.key),
    };
  });
}

export function parsePortfolio(value: unknown): Portfolio | undefined {
  return orNothing(() => {
    const fields = object(value);
    return {
      exchange: status(fields.exchange),
      day: optional(fields.day, text),
      browser: optional(fields.browser, account),
      bot: optional(fields.bot, account),
    };
  });
}

export type Reply =
  | { readonly status: 'sent' }
  | { readonly status: 'accepted'; readonly order: OrderInfo | undefined }
  | { readonly status: 'rejected'; readonly reason: RejectReason }
  | { readonly status: 'not_waiting' };

export function parseReply(value: unknown): Reply | undefined {
  return orNothing((): Reply => {
    const fields = object(value);
    const found = one(['sent', 'accepted', 'rejected', 'not_waiting'])(fields.status);
    if (found === 'accepted') return { status: found, order: optional(fields.order, order) };
    if (found === 'rejected') return { status: found, reason: rejection(fields.reason) };
    return { status: found };
  });
}

export function parseErrorCode(value: unknown): string | undefined {
  return orNothing(() => text(object(value).error));
}

export function parseKey(value: unknown): { username: string; key: string } | undefined {
  return orNothing(() => {
    const fields = object(value);
    return { username: text(fields.username), key: text(fields.key) };
  });
}

export function parseLive(data: unknown): LiveMessage | undefined {
  return orNothing((): LiveMessage => {
    const fields = object(JSON.parse(text(data)));
    const type = one(['exchange', 'order', 'not_confirmed', 'refresh'])(fields.type);
    switch (type) {
      case 'exchange':
        return { type, status: status(fields.status), day: optional(fields.day, text) };
      case 'order':
        return orderEvent(fields);
      case 'not_confirmed':
        return { type, click: text(fields.click) };
      case 'refresh':
        return { type };
    }
  });
}

export type Name = 'A' | 'B' | 'C';

export type Machine =
  | { readonly name: Name; readonly state: 'silent' }
  | {
      readonly name: Name;
      readonly state: 'leader' | 'follower';
      readonly term: number;
      readonly saved: number;
      readonly confirmed: number;
      readonly behind: number | undefined;
    };

export interface Takeover {
  readonly from: Name;
  readonly to: Name;
  readonly tookMs: number;
  readonly at: number;
}

export type Machines =
  | { readonly kind: 'one' }
  | {
      readonly kind: 'three';
      readonly trading: boolean;
      readonly machines: readonly Machine[];
      readonly takeover: Takeover | undefined;
    };

const name = one<Name>(['A', 'B', 'C']);

function machine(value: unknown): Machine {
  const fields = object(value);
  const state = one(['leader', 'follower', 'silent'])(fields.state);
  if (state === 'silent') return { name: name(fields.name), state };
  return {
    name: name(fields.name),
    state,
    term: count(fields.term),
    saved: count(fields.saved),
    confirmed: count(fields.confirmed),
    behind: optional(fields.behind, count),
  };
}

function takeover(value: unknown): Takeover {
  const fields = object(value);
  return {
    from: name(fields.from),
    to: name(fields.to),
    tookMs: count(fields.took_ms),
    at: count(fields.at),
  };
}

export function parseMachines(value: unknown): Machines | undefined {
  return orNothing((): Machines => {
    const fields = object(value);
    if (!flag(fields.watching)) return { kind: 'one' };
    const machines = list(fields.machines, machine);
    if (machines.map((found) => found.name).join('') !== 'ABC') fail();
    return {
      kind: 'three',
      trading: flag(fields.trading),
      machines,
      takeover: optional(fields.takeover, takeover),
    };
  });
}
