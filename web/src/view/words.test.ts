import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { describe, expect, it } from 'vitest';
import { newClick, type Click } from '../account/clicks';
import type { CancelReason, RejectReason } from '../account/types';
import { order } from '../account/testKit';
import { CANCELLATIONS, ERRORS, errorText, noticeText, outcome, REJECTIONS } from './words';

const docs = readFileSync(join(import.meta.dirname, '../../../docs/web-service.md'), 'utf8');

function listed(after: string): string[] {
  const line = docs.split('\n').find((found) => found.includes(after)) ?? '';
  const sentence = line.slice(line.indexOf(after) + after.length).split('.')[0] ?? '';
  return [...sentence.matchAll(/`(\w+)`/g)].map((found) => found[1] ?? '');
}

describe('plain words for everything the service can say', () => {
  it('covers every error code in its documentation', () => {
    const table = docs.slice(docs.indexOf('| Code | Status |'), docs.indexOf('### An account'));
    const codes = [...table.matchAll(/^\| `(\w+)` \|/gm)].map((found) => found[1] ?? '');
    expect(codes.length).toBeGreaterThan(12);
    expect(codes.filter((code) => !(code in ERRORS))).toEqual([]);
  });

  it('covers every reason for a refusal and for a cancel', () => {
    const rejections = listed('Reasons for a rejection are');
    const cancels = listed('Reasons for a cancel are');
    expect(rejections).toHaveLength(6);
    expect(cancels).toHaveLength(4);
    expect(rejections.filter((reason) => !(reason in REJECTIONS))).toEqual([]);
    expect(cancels.filter((reason) => !(reason in CANCELLATIONS))).toEqual([]);
  });

  it('has something to say about a code it does not know', () => {
    expect(errorText('new_one')).toBe('The service could not do that.');
    expect(errorText(undefined)).toBe('The service could not do that.');
    expect(noticeText({ code: 'too_fast' })).toContain('10 orders');
    expect(noticeText('not-waiting')).toContain('no longer waiting');
  });
});

const BODY = {
  click: 'a',
  day: 'd',
  symbol: 'BRASSOWL',
  side: 'buy',
  shares: 30,
  type: 'now',
} as const;

function click(changes: Partial<Click> = {}, body: Partial<Click['body']> = {}): Click {
  return { ...newClick({ ...BODY, ...body }), ...changes };
}

const accepted = (changes: Record<string, unknown>, more: Partial<Click> = {}, type = 'now') =>
  click(
    { phase: 'accepted', order: { ...(order(changes) as NonNullable<Click['order']>) }, ...more },
    { type: type as 'now' | 'limit' },
  );

describe('what the page says about a click', () => {
  it('never says bought before the exchange does', () => {
    for (const phase of ['sending', 'sent', 'resending'] as const) {
      expect(outcome(click({ phase }), []).text).not.toMatch(/bought/i);
    }
    expect(outcome(click({ phase: 'sent' }), []).text).toMatch(/^Sent: buy 30 BRASSOWL/);
    expect(outcome(accepted({}), []).text).not.toMatch(/bought/i);
  });

  it('says what was bought and at what price', () => {
    const done = accepted({ filled: 30, open: 0, state: 'done' });
    expect(outcome(done, [{ shares: 30, price: 864_200 }])).toEqual({
      tone: 'good',
      text: '30 bought at 86.42',
    });
    expect(
      outcome(done, [
        { shares: 10, price: 864_500 },
        { shares: 20, price: 864_200 },
      ]).text,
    ).toBe('30 bought at 86.42 to 86.45');
    expect(outcome(done, []).text).toBe('30 bought');
  });

  it('says a sale is a sale', () => {
    const done = accepted({ filled: 30, open: 0, state: 'done' });
    const sale = { ...done, body: { ...done.body, side: 'sell' as const } };
    expect(outcome(sale, []).text).toBe('30 sold');
  });

  it('says how much was filled and why the rest was cancelled', () => {
    const part = accepted(
      { filled: 10, open: 0, state: 'done' },
      { cancelled: 'nothing_left_to_trade' },
    );
    expect(outcome(part, [{ shares: 10, price: 864_200 }])).toEqual({
      tone: 'partial',
      text: '10 of 30 bought at 86.42. The other 20 were cancelled: nothing was left to trade within the price limit.',
    });
    const none = accepted({ open: 0, state: 'done' }, { cancelled: 'would_trade_with_yourself' });
    expect(outcome(none, []).text).toBe(
      'Nothing bought. The order was cancelled: it would have traded with your own order.',
    );
  });

  it('says a limit order is waiting', () => {
    expect(outcome(accepted({ price: 800_000 }, {}, 'limit'), []).text).toBe(
      '30 waiting to buy at 80.00 (BRASSOWL).',
    );
    const part = accepted({ price: 800_000, filled: 5, open: 25 }, {}, 'limit');
    expect(outcome(part, [{ shares: 5, price: 800_000 }]).text).toBe(
      '5 of 30 bought at 80.00. 25 waiting to buy at 80.00.',
    );
    expect(outcome(accepted({ filled: 5, open: 25 }), []).text).toBe('5 of 30 bought so far.');
  });

  it.each([
    'market_closed',
    'invalid_quantity',
    'unknown_stock',
    'invalid_price',
    'not_enough_money_or_shares',
    'other',
  ] satisfies RejectReason[])('explains a refusal for %s', (reason) => {
    const { tone, text } = outcome(click({ phase: 'rejected', rejected: reason }), []);
    expect(tone).toBe('bad');
    expect(text).toMatch(/^Refused: [a-z].+\. Nothing was bought\.$/);
    expect(text).not.toContain('_');
  });

  it('names what is short', () => {
    expect(REJECTIONS.not_enough_money_or_shares('buy')).toBe('not enough free money');
    expect(REJECTIONS.not_enough_money_or_shares('sell')).toBe('not enough free shares');
  });

  it('explains every cancel reason', () => {
    const reasons = Object.keys(CANCELLATIONS) as CancelReason[];
    const texts = reasons.map((reason) => CANCELLATIONS[reason]);
    expect(new Set(texts).size).toBe(4);
  });

  it('explains what stopped a click', () => {
    const text = (problem: Click['problem']) =>
      outcome(click({ phase: 'failed', problem }), []).text;
    expect(text('day-changed')).toContain('not sent again');
    expect(text('day-changed-unsent')).toContain('Nothing was sent');
    expect(text('day-ended')).toContain('midnight');
    expect(text('logged-out')).toContain('stopped following');
    expect(text('unreadable')).toContain('Check your portfolio');
    expect(text({ code: 'prices_away' })).toContain('Nothing was sent');
  });
});
