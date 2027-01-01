import { describe, expect, it } from 'vitest';
import { fillsOf, unanswered } from './clicks';
import { parsePortfolio } from './parse';
import { account, event, HELLO, ME, order, portfolio, testDesk } from './testKit';

const BUY = { symbol: 'BRASSOWL', side: 'buy', shares: 30, type: 'now' } as const;
const LIMIT = { ...BUY, type: 'limit', price: 800_000 } as const;
const BODY = { click: 'click000000001', day: 'OB20270102', ...BUY };

const error = (code: string) => ({ error: code, message: 'words' });

async function placed(details: Parameters<ReturnType<typeof testDesk>['desk']['place']>[0] = BUY) {
  const kit = testDesk();
  await kit.logIn();
  kit.desk.place(details);
  const first = () => {
    const click = kit.desk.read().clicks[0];
    if (!click) throw new Error('no click');
    return click;
  };
  const post = () => kit.server.pending('/api/orders');
  return { ...kit, first, post };
}

describe('logging in', () => {
  it('knows who is logged out, and opens nothing for them', async () => {
    const { desk, server, live } = testDesk();
    desk.start();
    await server.pending('/api/me').answer(401, error('not_logged_in'));
    expect(desk.read().session).toEqual({ kind: 'out', expired: false });
    expect(live.sockets).toHaveLength(0);
    expect(server.of('/api/portfolio')).toHaveLength(0);
  });

  it('keeps trying while the web service cannot be reached, waiting longer each time', async () => {
    const { desk, server, clock } = testDesk();
    desk.start();
    for (const wait of [500, 1_000, 2_000, 4_000, 5_000, 5_000]) {
      await server.pending('/api/me').answer(undefined);
      expect(desk.read().session.kind).toBe('unreachable');
      await clock.pass(wait - 1);
      expect(server.waiting('/api/me')).toBe(0);
      await clock.pass(1);
      expect(server.waiting('/api/me')).toBe(1);
    }
    await server.pending('/api/me').answer(502, undefined);
    expect(desk.read().session.kind).toBe('unreachable');
    await clock.pass(5_000);
    await server.pending('/api/me').answer(200, ME);
    expect(desk.read().session.kind).toBe('in');
  });

  it('says the login expired when a logged-in page is refused, and forgets the portfolio', async () => {
    const { desk, server, live, clock, logIn } = testDesk();
    await logIn();
    const socket = live.latest();
    await socket.drop();
    await clock.pass(500);
    await server.pending('/api/me').answer(401, error('not_logged_in'));
    expect(desk.read()).toMatchObject({
      session: { kind: 'out', expired: true },
      portfolio: undefined,
      day: undefined,
      online: false,
    });
    await clock.pass(60_000);
    expect(server.waiting('/api/me')).toBe(0);
    expect(live.sockets).toHaveLength(1);
  });

  it('logs out, and says so when it cannot', async () => {
    const { desk, server, live, logIn } = testDesk();
    await logIn();
    void desk.logOut();
    await server.pending('/auth/logout').answer(503, error('broken'));
    expect(desk.read().session.kind).toBe('in');
    expect(desk.read().notice).toBe('logout-failed');
    void desk.logOut();
    await server.pending('/auth/logout').answer(204);
    expect(desk.read().session).toEqual({ kind: 'out', expired: false });
    expect(live.latest().closedByPage).toBe(true);
  });

  it('ignores an answer that arrives after logging out', async () => {
    const { desk, server, live, clock, logIn } = testDesk();
    await logIn();
    await live.latest().say({ type: 'refresh' });
    const late = server.pending('/api/portfolio');
    void desk.logOut();
    await server.pending('/auth/logout').answer(204);
    await late.answer(200, portfolio());
    await clock.pass(1_000);
    expect(desk.read().portfolio).toBeUndefined();
  });

  it('warns after live updates fail several times without a word', async () => {
    const { desk, server, live, clock, logIn } = testDesk();
    await logIn();
    for (let attempt = 0; attempt < 4; attempt += 1) {
      await live.latest().drop();
      await clock.pass(5_000);
      await server.pending('/api/me').answer(200, ME);
    }
    expect(desk.read().liveTrouble).toBe(true);
    await live.latest().say(HELLO);
    expect(desk.read().liveTrouble).toBe(false);
  });
});

describe('placing an order', () => {
  it('sends one click with a fresh id and the day, and says nothing more than sent', async () => {
    const { desk, first, post } = await placed();
    expect(post().body).toEqual(BODY);
    expect(first().phase).toBe('sending');
    await post().answer(202, { status: 'sent' });
    expect(first().phase).toBe('sent');
    expect(desk.read().clicks).toHaveLength(1);
  });

  it('does not place a second order while one is unanswered, or right after a press', async () => {
    const { desk, server, clock, post } = await placed();
    desk.place(BUY);
    await post().answer(202, { status: 'sent' });
    desk.place(BUY);
    expect(server.of('/api/orders')).toHaveLength(1);
    await clock.pass(10_000);
    desk.place(BUY);
    expect(server.of('/api/orders')).toHaveLength(1);
  });

  it('holds a second press for a moment even when the answer is instant', async () => {
    const { desk, server, clock, post } = await placed();
    await post().answer(200, { status: 'rejected', reason: 'other' });
    desk.place(BUY);
    expect(server.of('/api/orders')).toHaveLength(1);
    await clock.pass(599);
    desk.place(BUY);
    expect(server.of('/api/orders')).toHaveLength(1);
    await clock.pass(1);
    desk.place(BUY);
    expect(server.of('/api/orders')).toHaveLength(2);
    expect(server.pending('/api/orders').body).toMatchObject({ click: 'click000000002' });
  });

  it('places nothing when logged out or before the day is known', async () => {
    const { desk, server, logIn } = testDesk();
    desk.place(BUY);
    await logIn({ ...ME, day: null, exchange: 'away' });
    desk.place(BUY);
    expect(server.of('/api/orders')).toHaveLength(0);
  });

  it('follows the events of its click to a full fill', async () => {
    const { live, first, post } = await placed();
    await live.latest().say(event('accepted'));
    expect(first().phase).toBe('accepted');
    await post().answer(202, { status: 'sent' });
    expect(first().phase).toBe('accepted');
    const filled = order({ filled: 30, open: 0, state: 'done' });
    await live.latest().say(event('filled', { shares: 30, price: 864_200, order: filled }));
    expect(first()).toMatchObject({
      phase: 'accepted',
      order: { filled: 30, state: 'done' },
      fills: [{ shares: 30, price: 864_200 }],
    });
  });

  it('keeps the remainder that was cancelled and why', async () => {
    const { live, first } = await placed();
    const part = order({ filled: 10, open: 20 });
    await live.latest().say(event('filled', { shares: 10, price: 864_200, order: part }));
    const rest = order({ filled: 10, open: 0, state: 'done' });
    await live
      .latest()
      .say(event('cancelled', { shares: 20, reason: 'nothing_left_to_trade', order: rest }));
    expect(first()).toMatchObject({
      cancelled: 'nothing_left_to_trade',
      order: { filled: 10, open: 0 },
    });
  });

  it('does not let a late answer undo what an event already said', async () => {
    const { live, first, post } = await placed();
    const done = order({ filled: 30, open: 0, state: 'done' });
    await live.latest().say(event('filled', { shares: 30, price: 864_200, order: done }));
    await post().answer(200, { status: 'accepted', order: order() });
    expect(first().order).toMatchObject({ filled: 30, state: 'done' });
  });

  it('shows a refusal, and a click already carried out', async () => {
    const refusal = await placed();
    await refusal.live.latest().say(event('rejected', { reason: 'invalid_price', order: null }));
    expect(refusal.first()).toMatchObject({ phase: 'rejected', rejected: 'invalid_price' });

    const again = await placed();
    await again.post().answer(200, { status: 'accepted', order: order({ filled: 30, open: 0 }) });
    expect(again.first()).toMatchObject({ phase: 'accepted', order: { filled: 30 } });
  });

  it.each([
    'bad_request',
    'unknown',
    'nobody_to_trade_with',
    'prices_away',
    'exchange_away',
    'account_opening',
    'too_fast',
    'other_origin',
  ])('says nothing was sent on %s, and does not try again', async (code) => {
    const { server, clock, first, post } = await placed();
    await post().answer(409, error(code));
    expect(first()).toMatchObject({ phase: 'failed', problem: { code } });
    await clock.pass(60_000);
    expect(server.of('/api/orders')).toHaveLength(1);
  });

  it.each([
    ['not_confirmed', 503, error('not_confirmed')],
    ['a broken service', 500, error('broken')],
    ['no answer at all', undefined, undefined],
    ['an answer that is not the service’s', 502, undefined],
    ['a success that cannot be read', 200, { status: 'what' }],
  ])('sends the very same body again after %s', async (_, status, body) => {
    const { server, clock, first, post } = await placed();
    await post().answer(status, body);
    expect(first().phase).toBe('resending');
    await clock.pass(500);
    expect(server.of('/api/orders').map((request) => request.body)).toEqual([BODY, BODY]);
  });

  it('keeps asking, more and more slowly, while a sent click cannot be settled', async () => {
    const { server, clock, first, post } = await placed();
    await post().answer(503, error('not_confirmed'));
    for (const [wait, code] of [
      [500, 'exchange_away'],
      [1_000, 'account_opening'],
      [2_000, 'too_fast'],
      [4_000, 'exchange_away'],
      [5_000, 'prices_away'],
    ] as const) {
      await clock.pass(wait - 1);
      expect(server.waiting('/api/orders')).toBe(0);
      await clock.pass(1);
      await post().answer(503, error(code));
      expect(first().phase).toBe('resending');
    }
    await clock.pass(5_000);
    await post().answer(200, { status: 'accepted', order: order({ filled: 30, open: 0 }) });
    expect(first().phase).toBe('accepted');
    const bodies = server.of('/api/orders').map((request) => request.body);
    expect(bodies).toHaveLength(7);
    for (const body of bodies) expect(body).toEqual(BODY);
  });

  it('treats an accepted-for-sending click as sent, so away never means nothing happened', async () => {
    const { live, clock, first, post } = await placed();
    await post().answer(202, { status: 'sent' });
    await live.latest().say({ type: 'not_confirmed', click: BODY.click });
    expect(post().body).toEqual(BODY);
    await post().answer(503, error('exchange_away'));
    expect(first().phase).toBe('resending');
    await clock.pass(500);
    await post().answer(202, { status: 'sent' });
    expect(first().phase).toBe('sent');
  });

  it('never sends a click again once the day has changed', async () => {
    const { server, clock, first, post } = await placed();
    await post().answer(503, error('not_confirmed'));
    await clock.pass(500);
    await post().answer(409, error('old_day'));
    expect(first()).toMatchObject({ phase: 'failed', problem: 'day-changed' });
    await clock.pass(60_000);
    expect(server.of('/api/orders')).toHaveLength(2);
  });

  it('says nothing was sent when the first try is already too late, and asks for the day', async () => {
    const { server, first, post } = await placed();
    await post().answer(409, error('old_day'));
    expect(first()).toMatchObject({ phase: 'failed', problem: 'day-changed-unsent' });
    expect(server.waiting('/api/me')).toBe(1);
  });

  it('drops the waiting click, unsent, when the live channel announces a new day', async () => {
    const { server, live, clock, first, post } = await placed();
    await post().answer(202, { status: 'sent' });
    await live.latest().say({ type: 'exchange', status: 'ready', day: 'OB20270103' });
    expect(first()).toMatchObject({ phase: 'failed', problem: 'day-changed' });
    await clock.pass(60_000);
    expect(server.of('/api/orders')).toHaveLength(1);
  });

  it('ends a waiting limit order when the day ends', async () => {
    const { live, first } = await placed(LIMIT);
    await live.latest().say(event('accepted'));
    await live.latest().say({ type: 'exchange', status: 'catching_up', day: null });
    expect(first().phase).toBe('accepted');
    await live.latest().say({ type: 'exchange', status: 'ready', day: 'OB20270103' });
    expect(first().problem).toBe('day-ended');
  });

  it('sends the same body again after the live connection is back', async () => {
    const { desk, server, live, clock, post } = await placed();
    await post().answer(202, { status: 'sent' });
    await live.latest().drop();
    await clock.pass(500);
    await server.pending('/api/me').answer(200, ME);
    expect(server.of('/api/orders')).toHaveLength(1);
    await live.latest().say(HELLO);
    expect(post().body).toEqual(BODY);
    expect(desk.read().online).toBe(true);
    await post().answer(200, { status: 'accepted', order: order({ filled: 30, open: 0 }) });
    expect(desk.read().clicks.filter(unanswered)).toHaveLength(0);
  });

  it('asks again about an unanswered click when told to refresh', async () => {
    const { server, live, post } = await placed();
    await post().answer(202, { status: 'sent' });
    await live.latest().say({ type: 'refresh' });
    expect(post().body).toEqual(BODY);
    expect(server.of('/api/orders')).toHaveLength(2);
  });

  it('never has the same click on its way twice', async () => {
    const { server, live } = await placed();
    await live.latest().say({ type: 'not_confirmed', click: BODY.click });
    await live.latest().say({ type: 'refresh' });
    expect(server.of('/api/orders')).toHaveLength(1);
  });

  it('does not resend a click that is already answered', async () => {
    const { server, live, post } = await placed();
    await post().answer(200, { status: 'rejected', reason: 'other' });
    await live.latest().say({ type: 'not_confirmed', click: BODY.click });
    await live.latest().say({ type: 'refresh' });
    expect(server.of('/api/orders')).toHaveLength(1);
  });

  it('is over when the login expires, and is not sent after logging in again', async () => {
    const { desk, server, clock, first, post } = await placed();
    await post().answer(401, error('not_logged_in'));
    expect(desk.read().session).toEqual({ kind: 'out', expired: true });
    expect(first()).toMatchObject({ phase: 'failed', problem: 'logged-out' });
    await clock.pass(60_000);
    expect(server.of('/api/orders')).toHaveLength(1);
  });

  it('finishes a limit order from the portfolio when its events were missed', async () => {
    const waiting = portfolio({ browser: account({ orders: [order()] }) });
    const { server, live, clock, first, post } = await placed(LIMIT);
    await post().answer(200, { status: 'accepted', order: order() });
    await server.pending('/api/portfolio').answer(200, waiting);
    await clock.pass(300);
    await live.latest().say({ type: 'refresh' });
    const traded = [
      { order: 1, symbol: 'BRASSOWL', side: 'buy', shares: 30, price: 800_000, time: 5 },
    ];
    await server
      .pending('/api/portfolio')
      .answer(200, portfolio({ browser: account({ trades: traded }) }));
    expect(first().order).toMatchObject({ state: 'done', filled: 30, open: 0 });
  });

  it('does not finish an order from a portfolio read before it was accepted', async () => {
    const { server, live, first, post } = await placed(LIMIT);
    await live.latest().say({ type: 'refresh' });
    const early = server.pending('/api/portfolio');
    await post().answer(200, { status: 'accepted', order: order() });
    await early.answer(200, portfolio());
    expect(first().order).toMatchObject({ state: 'waiting' });
  });
});

describe('the portfolio', () => {
  it('is read again after an event, once at a time and not back to back', async () => {
    const { server, live, clock, logIn } = testDesk();
    await logIn();
    const before = server.of('/api/portfolio').length;
    const bot = event('accepted', { account: 'bot', click: null });
    await live.latest().say(bot);
    await live.latest().say(bot);
    await live.latest().say(bot);
    expect(server.of('/api/portfolio')).toHaveLength(before + 1);
    await server.pending('/api/portfolio').answer(200, portfolio());
    await clock.pass(299);
    expect(server.of('/api/portfolio')).toHaveLength(before + 1);
    await clock.pass(1);
    expect(server.of('/api/portfolio')).toHaveLength(before + 2);
  });

  it('is asked for again, slowly, after a failure', async () => {
    const { server, live, clock, logIn, desk } = testDesk();
    await logIn();
    const before = server.of('/api/portfolio').length;
    await live.latest().say({ type: 'refresh' });
    await server.pending('/api/portfolio').answer(500, error('broken'));
    await clock.pass(4_999);
    expect(server.of('/api/portfolio')).toHaveLength(before + 1);
    await clock.pass(1);
    expect(server.of('/api/portfolio')).toHaveLength(before + 2);
    expect(desk.read().portfolio).toBeDefined();
  });

  it('is read again when the exchange comes back', async () => {
    const { server, live, clock, logIn, desk } = testDesk();
    await logIn();
    await live.latest().say({ type: 'exchange', status: 'away', day: null });
    expect(desk.read()).toMatchObject({ exchange: 'away', day: 'OB20270102' });
    const before = server.of('/api/portfolio').length;
    await clock.pass(1_000);
    await live.latest().say(HELLO);
    expect(server.of('/api/portfolio')).toHaveLength(before + 1);
  });
});

describe('cancelling', () => {
  const held = portfolio({ browser: account({ orders: [order()] }) });

  async function cancelled() {
    const kit = testDesk();
    await kit.logIn(ME, held);
    kit.desk.cancel('browser', 1);
    return kit;
  }

  it('sends the day, account and number once, and shows it as sent until the exchange answers', async () => {
    const { desk, server, live } = await cancelled();
    desk.cancel('browser', 1);
    expect(server.of('/api/cancel')).toHaveLength(1);
    expect(server.pending('/api/cancel').body).toEqual({
      day: 'OB20270102',
      account: 'browser',
      order: 1,
    });
    await server.pending('/api/cancel').answer(202, { status: 'sent' });
    expect(desk.read().cancelling).toEqual(new Set(['browser:1']));
    const done = order({ open: 0, state: 'done' });
    await live.latest().say(event('cancelled', { shares: 30, reason: 'asked', order: done }));
    expect(desk.read().cancelling).toEqual(new Set());
  });

  it('lets the button be pressed again if the exchange never answers', async () => {
    const { desk, server, clock } = await cancelled();
    await server.pending('/api/cancel').answer(202, { status: 'sent' });
    await clock.pass(5_000);
    expect(desk.read().cancelling).toEqual(new Set());
  });

  it.each([
    [200, { status: 'not_waiting' }, 'not-waiting'],
    [409, error('old_day'), 'day-changed'],
    [503, error('not_confirmed'), 'cancel-unsure'],
    [undefined, undefined, 'cancel-unsure'],
    [503, error('exchange_away'), { code: 'exchange_away' }],
    [429, error('too_fast'), { code: 'too_fast' }],
  ] as const)('explains an answer of %s', async (status, body, notice) => {
    const { desk, server } = await cancelled();
    await server.pending('/api/cancel').answer(status, body);
    expect(desk.read().notice).toEqual(notice);
    expect(desk.read().cancelling).toEqual(new Set());
  });
});

describe('the bot key', () => {
  it('is handed to the caller and kept nowhere', async () => {
    const { desk, server, logIn } = testDesk();
    await logIn();
    const made = desk.makeKey();
    await server.pending('/api/key').answer(201, { username: '1001', key: 'SECRETKEY9' });
    expect(await made).toEqual({ username: '1001', key: 'SECRETKEY9' });
    expect(JSON.stringify(desk.read())).not.toContain('SECRETKEY9');
    expect(server.waiting('/api/me')).toBe(1);
  });

  it('reports why it could not be made or switched off', async () => {
    const { desk, server, logIn } = testDesk();
    await logIn();
    const made = desk.makeKey();
    await server.pending('/api/key').answer(429, error('too_fast'));
    expect(await made).toEqual({ failed: 'too_fast' });
    const dropped = desk.dropKey();
    await server.pending('/api/key').answer(undefined);
    expect(await dropped).toBe(false);
    expect(desk.read().notice).toEqual({ code: 'broken' });
    const again = desk.dropKey();
    await server.pending('/api/key').answer(204);
    expect(await again).toBe(true);
  });
});

describe('what arrives late or out of order', () => {
  it('keeps a fill when a portfolio read before it still shows the order untouched', async () => {
    const { server, live, first, post } = await placed(LIMIT);
    await post().answer(200, { status: 'accepted', order: order() });
    const early = server.pending('/api/portfolio');
    const part = order({ open: 20, filled: 10 });
    await live.latest().say(event('filled', { shares: 10, price: 800_000, order: part }));
    await early.answer(200, portfolio({ browser: account({ orders: [order()] }) }));
    expect(first().order).toMatchObject({ open: 20, filled: 10 });
  });

  it('does not finish a waiting order from another day’s portfolio', async () => {
    const { server, first, post } = await placed(LIMIT);
    await post().answer(200, { status: 'accepted', order: order() });
    await server.pending('/api/portfolio').answer(200, portfolio({ day: 'OB20270103' }));
    expect(first().order).toMatchObject({ state: 'waiting' });
  });

  it('keeps only the latest twenty clicks', async () => {
    const { desk, server, clock, logIn } = testDesk();
    await logIn();
    for (let placed = 0; placed < 21; placed += 1) {
      desk.place(BUY);
      await server.pending('/api/orders').answer(200, { status: 'rejected', reason: 'other' });
      await clock.pass(600);
    }
    expect(desk.read().clicks).toHaveLength(20);
    expect(desk.read().clicks[0]?.body.click).toBe('click000000021');
  });

  it('ignores an answer to a request made before logging out', async () => {
    const { desk, server, post } = await placed();
    const old = post();
    void desk.logOut();
    await server.pending('/auth/logout').answer(204);
    desk.start();
    await server.pending('/api/me').answer(200, ME);
    await old.answer(401, error('not_logged_in'));
    expect(desk.read().session.kind).toBe('in');
  });

  it('frees a cancel button when the portfolio no longer lists the order', async () => {
    const { desk, server, live, clock, logIn } = testDesk();
    await logIn(ME, portfolio({ browser: account({ orders: [order()] }) }));
    desk.cancel('browser', 1);
    await server.pending('/api/cancel').answer(202, { status: 'sent' });
    await live.latest().say({ type: 'refresh' });
    await server.pending('/api/portfolio').answer(200, portfolio());
    await clock.pass(0);
    expect(desk.read().cancelling).toEqual(new Set());
  });

  it('reconnects quickly again after a connection that worked', async () => {
    const { server, live, clock, logIn } = testDesk();
    await logIn();
    for (const wait of [500, 1_000]) {
      await live.latest().drop();
      await clock.pass(wait);
      await server.pending('/api/me').answer(200, ME);
    }
    await live.latest().say(HELLO);
    await live.latest().drop();
    await clock.pass(500);
    expect(server.waiting('/api/me')).toBe(1);
  });

  it('stays logged in on the page when one check of the login fails', async () => {
    const { desk, server, live, clock, logIn } = testDesk();
    await logIn();
    await live.latest().drop();
    await clock.pass(500);
    await server.pending('/api/me').answer(undefined);
    expect(desk.read().session.kind).toBe('in');
  });
});

describe('answers that cross each other', () => {
  it('does not ask again about a click whose request failed after its event arrived', async () => {
    const { server, live, clock, first, post } = await placed();
    const done = order({ open: 0, filled: 30, state: 'done' });
    await live.latest().say(event('filled', { shares: 30, price: 864_200, order: done }));
    await post().answer(undefined);
    expect(first().phase).toBe('accepted');
    await clock.pass(60_000);
    expect(server.of('/api/orders')).toHaveLength(1);
  });

  it('does not finish a waiting order from figures read while the exchange is away', async () => {
    const { server, live, clock, first, post } = await placed(LIMIT);
    await live.latest().say(event('accepted'));
    await post().answer(202, { status: 'sent' });
    await server.pending('/api/portfolio').answer(200, portfolio({ exchange: 'away' }));
    await clock.pass(300);
    await server.pending('/api/portfolio').answer(200, portfolio({ exchange: 'away' }));
    expect(first().order?.state).toBe('waiting');
    await live.latest().say({ type: 'refresh' });
    await clock.pass(300);
    await server.pending('/api/portfolio').answer(200, portfolio());
    expect(first().order?.state).toBe('done');
  });

  it('frees a cancel button as soon as the live connection is back', async () => {
    const { desk, server, live, clock, logIn } = testDesk();
    await logIn(ME, portfolio({ browser: account({ orders: [order()] }) }));
    desk.cancel('browser', 1);
    await server.pending('/api/cancel').answer(202, { status: 'sent' });
    await live.latest().drop();
    await clock.pass(500);
    await server.pending('/api/me').answer(200, ME);
    expect(desk.read().cancelling.size).toBe(1);
    await live.latest().say(HELLO);
    expect(desk.read().cancelling.size).toBe(0);
  });

  it('shows the next person nothing of what the last one ordered', async () => {
    const { desk, server, live, clock, post } = await placed();
    await post().answer(200, { status: 'rejected', reason: 'other' });
    await live.latest().drop();
    desk.cancel('browser', 1);
    await server.pending('/api/cancel').answer(401, error('not_logged_in'));
    expect(desk.read().session.kind).toBe('out');
    expect(desk.read().clicks).toHaveLength(1);
    await clock.pass(500);
    await server.pending('/api/me').answer(200, { ...ME, username: 'ben', browser_account: 2000 });
    expect(desk.read().session).toMatchObject({ kind: 'in', me: { username: 'ben' } });
    expect(desk.read().clicks).toHaveLength(0);
  });

  it('gives no price while the trades it knows do not add up to what was filled', async () => {
    const { first, post } = await placed();
    await post().answer(200, {
      status: 'accepted',
      order: order({ open: 0, filled: 30, state: 'done' }),
    });
    const trade = { order: 1, symbol: 'BRASSOWL', side: 'buy', price: 864_200, time: 1 };
    const knowing = (shares: number) =>
      parsePortfolio(portfolio({ browser: account({ trades: [{ ...trade, shares }] }) }));
    expect(fillsOf(first(), knowing(10))).toEqual([]);
    expect(fillsOf(first(), knowing(30))).toMatchObject([{ shares: 30, price: 864_200 }]);
  });
});
