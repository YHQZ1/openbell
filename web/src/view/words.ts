import type { Click, Problem } from '../account/clicks';
import type { Notice } from '../account/desk';
import type { CancelReason, Fill, RejectReason } from '../account/types';
import type { Side } from '../market/types';
import { formatPrice, formatShares } from './format';

export const ERRORS: Readonly<Record<string, string>> = {
  bad_request: 'The page sent something the service could not read. Nothing was sent.',
  login_failed: 'The login did not finish. Try again.',
  not_logged_in: 'Log in first.',
  other_origin:
    'The service only takes requests from its own address. Nothing was sent. Check the address in the service’s config.',
  full: 'Openbell has no room for another person yet.',
  unknown: 'There is no such stock. Nothing was sent.',
  nobody_to_trade_with: 'Nobody is on the other side of the book right now. Nothing was sent.',
  old_day: 'That was meant for an earlier trading day. Nothing was sent.',
  too_fast: 'More than 10 orders, cancels and key changes in one second. Nothing was sent.',
  too_many_pages: 'Too many pages are open. Close some to get live updates.',
  account_opening: 'Your account is still being opened. Nothing was sent. Try again in a moment.',
  prices_away: 'The exchange’s prices are not available. Nothing was sent.',
  exchange_away: 'The exchange is not reachable. Nothing was sent.',
  not_confirmed: 'It may or may not have arrived. Check your portfolio.',
  broken: 'Something went wrong in the service.',
};

export function errorText(code: string | undefined): string {
  return (code === undefined ? undefined : ERRORS[code]) ?? 'The service could not do that.';
}

export const REJECTIONS: Record<RejectReason, (side: Side) => string> = {
  market_closed: () => 'the market is closed',
  invalid_quantity: () => 'that number of shares is not allowed',
  unknown_stock: () => 'there is no such stock',
  invalid_price: () => 'that price is not allowed',
  not_enough_money_or_shares: (side) =>
    side === 'buy' ? 'not enough free money' : 'not enough free shares',
  other: () => 'the exchange gave no further reason',
};

export const CANCELLATIONS: Record<CancelReason, string> = {
  market_closed: 'the market closed',
  nothing_left_to_trade: 'nothing was left to trade within the price limit',
  would_trade_with_yourself: 'it would have traded with your own order',
  asked: 'you cancelled it',
};

const DONE = { buy: 'bought', sell: 'sold' } as const;

function prices(fills: readonly Fill[]): string {
  if (fills.length === 0) return '';
  const all = fills.map((fill) => fill.price);
  const low = Math.min(...all);
  const high = Math.max(...all);
  return low === high
    ? ` at ${formatPrice(low)}`
    : ` at ${formatPrice(low)} to ${formatPrice(high)}`;
}

export interface Outcome {
  readonly tone: 'waiting' | 'good' | 'partial' | 'bad';
  readonly text: string;
}

function problemText(problem: Problem): string {
  if (typeof problem === 'object') return errorText(problem.code);
  return {
    'day-changed':
      'A new trading day started before an answer came. The order was not sent again. Check your portfolio.',
    'day-changed-unsent': 'A new trading day has started. Nothing was sent. Try again.',
    'day-ended': 'The trading day ended. Waiting orders are cancelled at midnight UTC.',
    'logged-out':
      'This page stopped following your last order. Your portfolio shows what happened.',
    unreadable: 'The service gave an answer this page cannot read. Check your portfolio.',
  }[problem];
}

export function outcome(click: Click, fills: readonly Fill[]): Outcome {
  const { side, shares, symbol, type } = click.body;
  const what = `${side} ${formatShares(shares)} ${symbol}`;
  switch (click.phase) {
    case 'sending':
      return { tone: 'waiting', text: `Sending: ${what}…` };
    case 'sent':
      return { tone: 'waiting', text: `Sent: ${what}. Waiting for the exchange to answer.` };
    case 'resending':
      return {
        tone: 'waiting',
        text: `Not confirmed yet: ${what}. Asking again with the same order.`,
      };
    case 'rejected':
      return {
        tone: 'bad',
        text: `Refused: ${REJECTIONS[click.rejected ?? 'other'](side)}. Nothing was ${DONE[side]}.`,
      };
    case 'failed':
      return { tone: 'bad', text: problemText(click.problem ?? 'unreadable') };
    case 'accepted':
      break;
  }
  const order = click.order;
  if (!order) return { tone: 'waiting', text: `The exchange has your order to ${what}.` };
  const filled = formatShares(order.filled);
  const total = formatShares(order.shares);
  const rest = order.shares - order.filled;
  if (order.state === 'done') {
    if (rest === 0) {
      return { tone: 'good', text: `${filled} ${DONE[side]}${prices(fills)}` };
    }
    const why = click.cancelled ? `: ${CANCELLATIONS[click.cancelled]}` : '';
    if (order.filled === 0) {
      return { tone: 'bad', text: `Nothing ${DONE[side]}. The order was cancelled${why}.` };
    }
    return {
      tone: 'partial',
      text: `${filled} of ${total} ${DONE[side]}${prices(fills)}. The other ${formatShares(rest)} were cancelled${why}.`,
    };
  }
  if (type === 'limit') {
    const waiting = `${formatShares(order.open)} waiting to ${side} at ${formatPrice(order.price)}`;
    return order.filled === 0
      ? { tone: 'waiting', text: `${waiting} (${symbol}).` }
      : {
          tone: 'partial',
          text: `${filled} of ${total} ${DONE[side]}${prices(fills)}. ${waiting}.`,
        };
  }
  return order.filled === 0
    ? { tone: 'waiting', text: `The exchange has your order to ${what}.` }
    : { tone: 'partial', text: `${filled} of ${total} ${DONE[side]} so far${prices(fills)}.` };
}

export function noticeText(notice: Notice): string {
  if (typeof notice === 'object') return errorText(notice.code);
  return {
    'logout-failed': 'Could not log out. Try again.',
    'cancel-unsure': 'The cancel may or may not have arrived. Cancelling again does no harm.',
    'day-changed': 'A new trading day has started. Waiting orders were cancelled at midnight UTC.',
    'not-waiting': 'That order is no longer waiting.',
  }[notice];
}
