import type { Reply } from './parse';
import type {
  CancelReason,
  Fill,
  OrderBody,
  OrderEvent,
  OrderInfo,
  Portfolio,
  RejectReason,
} from './types';

export type Problem =
  | 'day-changed'
  | 'day-changed-unsent'
  | 'day-ended'
  | 'logged-out'
  | 'unreadable'
  | { readonly code: string };

export interface Click {
  readonly body: OrderBody;
  readonly phase: 'sending' | 'sent' | 'resending' | 'accepted' | 'rejected' | 'failed';
  readonly maybeSent: boolean;
  readonly order: OrderInfo | undefined;
  readonly fills: readonly Fill[];
  readonly cancelled: CancelReason | undefined;
  readonly rejected: RejectReason | undefined;
  readonly problem: Problem | undefined;
}

export function newClick(body: OrderBody): Click {
  return {
    body,
    phase: 'sending',
    maybeSent: false,
    order: undefined,
    fills: [],
    cancelled: undefined,
    rejected: undefined,
    problem: undefined,
  };
}

export function unanswered(click: Click): boolean {
  return click.phase === 'sending' || click.phase === 'sent' || click.phase === 'resending';
}

export function open(click: Click): boolean {
  return click.phase === 'accepted' && click.order?.state === 'waiting';
}

export function failed(click: Click, problem: Problem): Click {
  return { ...click, phase: 'failed', problem };
}

function progress(order: OrderInfo): number {
  return order.shares - order.open;
}

function accepted(click: Click, order: OrderInfo | undefined): Click {
  const newer =
    order && (!click.order || progress(order) >= progress(click.order)) ? order : click.order;
  return { ...click, phase: 'accepted', maybeSent: true, order: newer, problem: undefined };
}

export function replied(click: Click, reply: Reply): Click {
  switch (reply.status) {
    case 'sent':
      return unanswered(click) ? { ...click, phase: 'sent', maybeSent: true } : click;
    case 'accepted':
      return accepted(click, reply.order);
    case 'rejected':
      return { ...click, phase: 'rejected', rejected: reply.reason, problem: undefined };
    case 'not_waiting':
      return failed(click, 'unreadable');
  }
}

const MAY_HAVE_ARRIVED = new Set(['not_confirmed', 'broken']);
const TRY_AGAIN_IF_SENT = new Set(['exchange_away', 'prices_away', 'account_opening', 'too_fast']);

export function refused(click: Click, code: string | undefined): Click {
  if (code === undefined || MAY_HAVE_ARRIVED.has(code)) {
    return { ...click, phase: 'resending', maybeSent: true };
  }
  if (click.maybeSent && TRY_AGAIN_IF_SENT.has(code)) return { ...click, phase: 'resending' };
  if (code === 'old_day') {
    return failed(click, click.maybeSent ? 'day-changed' : 'day-changed-unsent');
  }
  return failed(click, { code });
}

export function heard(click: Click, event: OrderEvent): Click {
  if (event.what === 'rejected') {
    return { ...click, phase: 'rejected', rejected: event.reason, problem: undefined };
  }
  const next = accepted(click, event.order);
  if (event.what === 'filled') {
    return { ...next, fills: [...click.fills, { shares: event.shares, price: event.price }] };
  }
  return event.what === 'cancelled' ? { ...next, cancelled: event.reason } : next;
}

export function newDay(click: Click, day: string): Click {
  if (click.body.day === day) return click;
  if (unanswered(click)) return failed(click, 'day-changed');
  return open(click) ? failed(click, 'day-ended') : click;
}

export function reconciled(click: Click, portfolio: Portfolio): Click {
  const number = click.order?.number;
  const account = portfolio.browser;
  if (!open(click) || !account || portfolio.exchange !== 'ready' || !click.order) return click;
  if (portfolio.day !== click.body.day) return click;
  const waiting = account.orders.find((order) => order.number === number);
  if (waiting) return accepted(click, waiting);
  const filled = account.trades
    .filter((trade) => trade.order === number)
    .reduce((sum, trade) => sum + trade.shares, 0);
  return {
    ...click,
    order: { ...click.order, open: 0, filled: Math.max(filled, click.order.filled), state: 'done' },
  };
}

export function fillsOf(click: Click, portfolio: Portfolio | undefined): readonly Fill[] {
  const filled = click.order?.filled ?? 0;
  const total = (fills: readonly Fill[]) => fills.reduce((sum, fill) => sum + fill.shares, 0);
  if (total(click.fills) === filled) return click.fills;
  const number = click.order?.number;
  const trades =
    portfolio?.day === click.body.day
      ? (portfolio.browser?.trades.filter((trade) => trade.order === number) ?? [])
      : [];
  return total(trades) === filled ? trades : [];
}
