import { act, Profiler } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { ASK_EVERY_MS, createMachines } from '../account/machines';
import type { Quotes } from '../account/quotes';
import {
  account,
  event,
  fakeClock,
  fakeHttp,
  ME,
  order,
  portfolio,
  testDesk,
} from '../account/testKit';
import type { MarketSource, MarketState } from '../market/types';
import { App } from './App';
import { Ticket } from './Ticket';

const market: MarketState = {
  connection: 'live',
  exchange: 'live',
  problem: undefined,
  date: '2027-01-02',
  instruments: [{ symbol: 'QUILLFOX' }, { symbol: 'BRASSOWL' }],
  symbol: 'BRASSOWL',
  time: 14_400_000,
  paused: false,
  speed: 1,
  status: 'playing',
  faults: 0,
  lastPrice: 864_000,
  book: {
    bids: [{ price: 863_900, shares: 300 }],
    asks: [{ price: 864_200, shares: 400 }],
  },
  trades: [],
  history: { first: 0, end: 0, at: () => undefined },
};

function fakeSource(changes: Partial<MarketState> = {}, kind: MarketSource['kind'] = 'live') {
  let state = { ...market, ...changes };
  const listeners = new Set<() => void>();
  const source = {
    kind,
    day: kind === 'recorded' ? { start: 0, end: 1 } : undefined,
    read: () => state,
    subscribe: (listener: () => void) => {
      listeners.add(listener);
      return () => listeners.delete(listener);
    },
    select: vi.fn<MarketSource['select']>(),
    setPaused: vi.fn<MarketSource['setPaused']>(),
    setSpeed: vi.fn<MarketSource['setSpeed']>(),
    restart: vi.fn<MarketSource['restart']>(),
  } satisfies MarketSource;
  const change = (next: Partial<MarketState>) => {
    act(() => {
      state = { ...state, ...next };
      for (const listener of listeners) listener();
    });
  };
  return { source, change, listeners };
}

let root: Root;

beforeEach(() => {
  vi.stubGlobal('IS_REACT_ACT_ENVIRONMENT', true);
  const container = document.createElement('div');
  document.body.replaceChildren(container);
  root = createRoot(container);
});

afterEach(() => {
  act(() => {
    root.unmount();
  });
  window.history.replaceState(null, '', '/');
  vi.unstubAllGlobals();
});

const doing = async (run: () => unknown) => {
  await act(async () => {
    await run();
  });
};

const unwatched = () => createMachines(fakeHttp().http, fakeClock().delay);

function open(path: string, quotes?: Quotes, changes: Partial<MarketState> = {}) {
  window.history.replaceState(null, '', path);
  const kit = testDesk();
  const market = fakeSource(changes);
  act(() => {
    root.render(
      <App source={market.source} desk={kit.desk} quotes={quotes} machines={unwatched()} />,
    );
  });
  const answer = (at: string, status: number, body?: unknown) =>
    doing(() => kit.server.pending(at).answer(status, body));
  const signIn = (me: Record<string, unknown> = ME, held: unknown = portfolio()) =>
    doing(() => kit.logIn(me, held));
  const signOut = async () => {
    await doing(() => {
      kit.desk.start();
    });
    await answer('/api/me', 401, { error: 'not_logged_in' });
  };
  return { ...kit, ...market, answer, signIn, signOut };
}

const text = () => document.body.textContent.replace(/\s+/g, ' ');
const all = (selector: string) => [...document.querySelectorAll<HTMLElement>(selector)];

function find(selector: string): HTMLElement {
  const found = document.querySelector<HTMLElement>(selector);
  if (!found) throw new Error(`nothing matches ${selector}`);
  return found;
}

function button(label: string | RegExp): HTMLButtonElement {
  const found = [...document.querySelectorAll('button')].find((b) => {
    const name = b.getAttribute('aria-label') ?? b.textContent;
    return typeof label === 'string' ? name === label : label.test(name);
  });
  if (!found) throw new Error(`no button ${String(label)}`);
  return found;
}

const press = (element: HTMLElement) =>
  doing(() => {
    element.click();
  });

const follow = (label: string) =>
  press([...document.querySelectorAll('a')].find((a) => a.textContent === label) ?? find('nope'));

async function type(input: HTMLInputElement, value: string) {
  await doing(() => {
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')?.set?.call(input, value);
    input.dispatchEvent(new Event('input', { bubbles: true }));
  });
}

const shares = () => find('.ticket input[inputmode="numeric"]') as HTMLInputElement;
const price = () => find('.ticket input[inputmode="decimal"]') as HTMLInputElement;
const choose = (value: string) => press(find(`.ticket input[value="${value}"]`));
const cost = () => all('.cost dd').map((found) => found.textContent);
const said = () => find('.ticket .outcome').textContent;

describe('getting around', () => {
  it.each(['/', '/market', '/portfolio', '/bot', '/machines', '/login-failed', '/nowhere'])(
    'does not lay out %s twice by giving the page and its contents one class',
    async (path) => {
      const page = open(path);
      await page.signIn();
      const outer = [...find('.page').classList];
      expect(outer.filter((name) => document.querySelector(`.page .${name}`))).toEqual([]);
    },
  );

  it.each([
    ['/login-failed?why=full', 'Openbell has no room for another person yet.'],
    ['/login-failed?why=broken', 'Something went wrong in the service.'],
    ['/login-failed', 'The login did not finish. Try again.'],
    ['/login-failed?why=<b>x</b>', 'The service could not do that.'],
  ])('%s says why nobody was logged in', async (path, why) => {
    const page = open(path);
    await page.signOut();
    expect(text()).toContain(why);
    expect(find('.message a.button').getAttribute('href')).toBe('/auth/login');
  });

  it('moves between pages without reloading, marks where you are and names the tab', async () => {
    const page = open('/');
    await page.signOut();
    expect(find('h1').textContent).toContain('A working stock exchange');
    expect(document.title).toBe('Openbell');
    await follow('Portfolio');
    expect(window.location.pathname).toBe('/portfolio');
    expect(document.title).toBe('Openbell · portfolio');
    expect(find('[aria-current="page"]').textContent).toBe('Portfolio');
    expect(document.activeElement).toBe(find('.page'));
    await follow('Your bot');
    expect(document.title).toBe('Openbell · your bot');
    await follow('Market');
    expect(document.title).toBe('Openbell · live market');
    await doing(() => {
      window.history.replaceState(null, '', '/nowhere');
      window.dispatchEvent(new PopStateEvent('popstate'));
    });
    expect(text()).toContain('There is no page here.');
  });

  it('leaves a click with a modifier to the browser', async () => {
    const page = open('/');
    await page.signOut();
    const link = [...document.querySelectorAll('a')].find((a) => a.textContent === 'Market');
    const held = new MouseEvent('click', { bubbles: true, cancelable: true, metaKey: true });
    await doing(() => link?.dispatchEvent(held));
    expect(held.defaultPrevented).toBe(false);
  });

  it('offers the login to a visitor and logs a person out', async () => {
    const page = open('/market');
    await page.signOut();
    expect(find('.nav .button').getAttribute('href')).toBe('/auth/login');

    const person = open('/market');
    await person.signIn();
    expect(find('.who').textContent).toBe('asha');
    await press(button('Log out'));
    await person.answer('/auth/logout', 204);
    expect(find('.nav .account').textContent).toBe('Log in with GitHub');
  });
});

describe('the front page', () => {
  it('shows one stock from the market and the recorded facts, logged in or not', () => {
    const page = open('/', undefined, { symbol: 'BRASSOWL' });
    expect(text()).toContain('BRASSOWL');
    expect(find('.mid').textContent).toBe('86.40');
    const first = [...find('.meet-row').children].map((cell) => cell.textContent);
    expect(first).toEqual(['300', '', '86.39', '86.42', '', '400']);
    expect(find('.meet-row .bar.sell i').style.width).toBe('100.0%');
    expect(find('.meet-row .bar.buy i').style.width).toBe('75.0%');
    for (const fact of ['268,744,780', '1,500 kills', '300,000 a second']) {
      expect(text()).toContain(fact);
    }
    expect(page.source.select).not.toHaveBeenCalled();
    page.change({ book: { bids: [], asks: [{ price: 864_300, shares: 5 }] } });
    expect([...find('.meet-row').children].map((cell) => cell.textContent)).toEqual([
      '',
      '',
      '',
      '86.43',
      '',
      '5',
    ]);
  });

  it('picks the stock to show', () => {
    const page = open('/', undefined, { symbol: undefined });
    expect(page.source.select).toHaveBeenCalledWith('BRASSOWL');
  });

  it('works with the feed and the web service both down', async () => {
    const page = open('/', undefined, {
      connection: 'disconnected',
      exchange: undefined,
      symbol: undefined,
      instruments: [],
      book: { bids: [], asks: [] },
      lastPrice: undefined,
    });
    await doing(() => {
      page.desk.start();
    });
    await doing(() => page.server.pending('/api/me').answer(undefined));
    expect(text()).toContain('The market feed is not reachable');
    expect(text()).toContain('Logging in is unavailable right now');
    expect(text()).toContain('Watch the market');
    expect(text()).not.toContain('Log in with GitHub');
  });
});

describe('the ticket', () => {
  async function ticket() {
    const page = open('/market');
    await page.signIn();
    return page;
  }

  it('offers the login to a visitor and is absent where nothing can be traded', async () => {
    const page = open('/market');
    await page.signOut();
    expect(find('.ticket').textContent).toContain('Log in to buy and sell with play money.');
    act(() => {
      root.render(
        <App
          source={fakeSource({}, 'recorded').source}
          desk={page.desk}
          quotes={undefined}
          machines={unwatched()}
        />,
      );
    });
    expect(document.querySelector('.ticket')).toBeNull();
    act(() => {
      root.render(
        <App
          source={fakeSource({}, 'simulated').source}
          desk={page.desk}
          quotes={undefined}
          machines={unwatched()}
        />,
      );
    });
    expect(document.querySelector('.ticket')).toBeNull();
  });

  it('shows the best price and the most a buy-now order can cost, following the book', async () => {
    const page = await ticket();
    expect(cost()).toEqual(['86.42', '—']);
    await type(shares(), '30');
    expect(cost()).toEqual(['86.42', '$2,722.20']);
    expect(text()).toContain('The most this can cost');
    expect(button('Buy 30 BRASSOWL')).toBeDefined();
    page.change({ book: { bids: [], asks: [{ price: 870_000, shares: 1 }] } });
    expect(cost()).toEqual(['87.00', '$2,740.50']);
    page.change({ book: { bids: [], asks: [] } });
    expect(cost()).toEqual(['—', '—']);
  });

  it('shows the least a sale can bring, and the named price for a limit', async () => {
    await ticket();
    await type(shares(), '10');
    await choose('sell');
    expect(cost()).toEqual(['86.39', '$820.80']);
    await choose('limit');
    await type(price(), '90');
    expect(cost()).toEqual(['86.39', '$900.00']);
    await choose('buy');
    await type(price(), '80.5');
    expect(cost()).toEqual(['86.42', '$805.00']);
  });

  it('refuses what is not a number of shares or a price, and says why', async () => {
    const page = await ticket();
    await press(button('Buy BRASSOWL'));
    expect(find('[role="alert"]').textContent).toBe('Enter how many shares.');
    await type(shares(), '1.5');
    await press(button('Buy BRASSOWL'));
    expect(find('[role="alert"]').textContent).toContain('whole number');
    expect(shares().getAttribute('aria-invalid')).toBe('true');
    await type(shares(), '5');
    await choose('limit');
    await type(price(), '80.001');
    await press(button('Buy 5 BRASSOWL'));
    expect(find('[role="alert"]').textContent).toContain('whole cents');
    expect(price().getAttribute('aria-invalid')).toBe('true');
    expect(page.server.of('/api/orders')).toHaveLength(0);
  });

  it('sends a now order without a price and a limit order with one', async () => {
    const page = await ticket();
    await type(shares(), '30');
    await press(button('Buy 30 BRASSOWL'));
    expect(page.server.pending('/api/orders').body).toEqual({
      click: 'click000000001',
      day: 'OB20270102',
      symbol: 'BRASSOWL',
      side: 'buy',
      shares: 30,
      type: 'now',
    });
    await page.answer('/api/orders', 200, { status: 'rejected', reason: 'other' });
    await doing(() => page.clock.pass(600));
    await choose('sell');
    await choose('limit');
    await type(price(), '90.25');
    await press(button('Sell 30 BRASSOWL'));
    expect(page.server.pending('/api/orders').body).toMatchObject({
      side: 'sell',
      type: 'limit',
      price: 902_500,
    });
  });

  it('sends no price with a now order after a price was typed for a limit', async () => {
    const page = open('/market');
    await page.signIn();
    await choose('limit');
    await type(shares(), '5');
    await type(price(), '80');
    await choose('now');
    await press(find('.ticket button[type="submit"]'));
    expect(page.server.pending('/api/orders').body).toMatchObject({ type: 'now', shares: 5 });
    expect(page.server.pending('/api/orders').body).not.toHaveProperty('price');
  });

  it('says sent until the exchange answers, then what was bought, in an announced place', async () => {
    const page = await ticket();
    await type(shares(), '30');
    await press(button('Buy 30 BRASSOWL'));
    expect(find('.ticket .outcome').getAttribute('role')).toBe('status');
    expect(said()).toContain('Sending');
    await page.answer('/api/orders', 202, { status: 'sent' });
    expect(said()).toBe('Sent: buy 30 BRASSOWL. Waiting for the exchange to answer.');
    expect(text()).not.toContain('bought');
    const filled = order({ filled: 30, open: 0, state: 'done' });
    await doing(() =>
      page.live.latest().say(event('filled', { shares: 30, price: 864_200, order: filled })),
    );
    expect(said()).toBe('30 bought at 86.42');
  });

  it('cannot buy twice by pressing twice, double-clicking or holding Enter', async () => {
    const page = await ticket();
    await type(shares(), '30');
    const send = button('Buy 30 BRASSOWL');
    await press(send);
    await press(send);
    expect(send.disabled).toBe(true);
    expect(page.server.of('/api/orders')).toHaveLength(1);
    await page.answer('/api/orders', 200, { status: 'rejected', reason: 'other' });
    await doing(() => page.clock.pass(600));
    const second = new MouseEvent('click', { bubbles: true, cancelable: true, detail: 2 });
    await doing(() => send.dispatchEvent(second));
    expect(second.defaultPrevented).toBe(true);
    const held = new KeyboardEvent('keydown', {
      key: 'Enter',
      bubbles: true,
      cancelable: true,
      repeat: true,
    });
    await doing(() => shares().dispatchEvent(held));
    expect(held.defaultPrevented).toBe(true);
    expect(page.server.of('/api/orders')).toHaveLength(1);
  });

  it('cannot be sent while the exchange is away or catching up, and says so', async () => {
    const page = await ticket();
    await type(shares(), '1');
    await doing(() => page.live.latest().say({ type: 'exchange', status: 'away', day: null }));
    expect(button('Buy 1 BRASSOWL').disabled).toBe(true);
    expect(text()).toContain('The exchange is away');
    await doing(() =>
      page.live.latest().say({ type: 'exchange', status: 'catching_up', day: null }),
    );
    expect(text()).toContain('catching up');
    await doing(() =>
      page.live.latest().say({ type: 'exchange', status: 'ready', day: 'OB20270102' }),
    );
    expect(button('Buy 1 BRASSOWL').disabled).toBe(false);
  });

  it('tells a person whose login expired what became of the last click', async () => {
    const page = await ticket();
    await type(shares(), '1');
    await press(button('Buy 1 BRASSOWL'));
    await page.answer('/api/orders', 401, { error: 'not_logged_in' });
    expect(find('.ticket').textContent).toContain('Your login has expired.');
    expect(find('.ticket').textContent).toContain('Your portfolio shows what happened');
  });

  it('is not rendered again when only the market moves', async () => {
    const page = await ticket();
    const market = fakeSource();
    let renders = 0;
    act(() => {
      root.render(
        <Profiler id="ticket" onRender={() => (renders += 1)}>
          <Ticket desk={page.desk} source={market.source} />
        </Profiler>,
      );
    });
    await type(shares(), '30');
    const before = renders;
    for (let tick = 1; tick <= 100; tick += 1) {
      market.change({
        time: tick,
        book: { bids: [], asks: [{ price: 864_200 + tick * 100, shares: 1 }] },
      });
    }
    expect(renders).toBe(before);
    expect(cost()[0]).toBe('87.42');
  });
});

describe('the portfolio page', () => {
  const held = portfolio({
    browser: account({
      cash: 957_274_000,
      cash_set_aside: 4_000_000,
      shares: [{ symbol: 'BRASSOWL', shares: 30, set_aside: 10 }],
      orders: [order({ number: 2, price: 800_000, shares: 5, open: 5 })],
      trades: [
        { order: 1, symbol: 'BRASSOWL', side: 'buy', shares: 30, price: 864_200, time: 3_661e9 },
      ],
    }),
    bot: account({
      account: 1001,
      orders: [order({ number: 7, side: 'sell', symbol: 'QUILLFOX', price: 445_000 })],
      trades: [
        { order: 6, symbol: 'QUILLFOX', side: 'sell', shares: 4, price: 420_000, time: 7_200e9 },
      ],
    }),
  });

  const quotes = (prices: Record<string, number>): Quotes & { pass: () => Promise<void> } => {
    let waiting: (() => void)[] = [];
    return {
      price: (symbol) => Promise.resolve(prices[symbol]),
      delay: (_, run) => waiting.push(run),
      pass() {
        const due = waiting;
        waiting = [];
        return doing(() => {
          for (const run of due) run();
        });
      },
    };
  };

  it('shows both accounts, their worth at the latest price, and what is set aside', async () => {
    const prices: Record<string, number> = { BRASSOWL: 864_000 };
    const source = quotes(prices);
    const page = open('/portfolio', source);
    await page.signIn(ME, held);
    const totals = all('.total').map((found) => found.textContent);
    expect(totals).toEqual(['Worth $98,319.40', 'Worth $100,000.00']);
    expect(text()).toContain('$95,727.40 in cash, of which $400.00 is set aside');
    expect(text()).toContain('30 (10 set aside)');
    prices.BRASSOWL = 900_000;
    await source.pass();
    expect(all('.total')[0]?.textContent).toBe('Worth $98,427.40');
  });

  it('gives no worth without a price, and says when no price can be had', async () => {
    const page = open('/portfolio', quotes({}));
    await page.signIn(ME, held);
    expect(all('.total')[0]?.textContent).toBe('Worth —');

    const blind = open('/portfolio');
    await blind.signIn(ME, held);
    expect(text()).toContain('Latest prices need the live market');
  });

  it('lists the waiting orders of both and cancels the right one', async () => {
    const page = open('/portfolio');
    await page.signIn(ME, held);
    expect(text()).toContain('Buy 5');
    await press(button('Cancel the bot’s sell 30 QUILLFOX at 44.50'));
    expect(page.server.pending('/api/cancel').body).toEqual({
      day: 'OB20270102',
      account: 'bot',
      order: 7,
    });
    expect(button(/bot’s sell/).disabled).toBe(true);
    expect(button('Cancel buy 5 BRASSOWL at 80.00').disabled).toBe(false);
    await page.answer('/api/cancel', 200, { status: 'not_waiting' });
    expect(text()).toContain('That order is no longer waiting.');
  });

  it('does not offer to cancel while the exchange is away', async () => {
    const page = open('/portfolio');
    await page.signIn(ME, held);
    await doing(() => page.live.latest().say({ type: 'exchange', status: 'away', day: null }));
    expect(button('Cancel buy 5 BRASSOWL at 80.00').disabled).toBe(true);
  });

  it('lists past trades of both, newest first', async () => {
    const page = open('/portfolio');
    await page.signIn(ME, held);
    const rows = all('.past tbody tr').map((row) => [...row.children].map((c) => c.textContent));
    expect(rows).toEqual([
      ['02:00:00', 'Bot', 'Sold 4', 'QUILLFOX', '42.00'],
      ['01:01:01', 'You', 'Bought 30', 'BRASSOWL', '86.42'],
    ]);
  });

  it('shows a long list of trades a part at a time', async () => {
    const trades = Array.from({ length: 120 }, (_, i) => ({
      order: 1,
      symbol: 'BRASSOWL',
      side: 'buy',
      shares: 1,
      price: 1,
      time: i,
    }));
    const page = open('/portfolio');
    await page.signIn(ME, portfolio({ browser: account({ trades }) }));
    expect(all('.past tbody tr')).toHaveLength(50);
    await press(button('Show more (70 left)'));
    expect(all('.past tbody tr')).toHaveLength(100);
  });

  it('says when the figures are old and the bot has no account', async () => {
    const page = open('/portfolio');
    await page.signIn(ME, portfolio({ bot: null }));
    expect(text()).toContain('Your bot has no account yet.');
    expect(text()).toContain('No order is waiting.');
    await doing(() => page.live.latest().say({ type: 'exchange', status: 'away', day: null }));
    expect(text()).toContain('These are the last figures known.');
  });

  it('asks a visitor to log in', async () => {
    const page = open('/portfolio');
    await page.signOut();
    expect(text()).toContain('Log in to see your portfolio.');
  });

  it('says the service cannot be reached', async () => {
    const page = open('/portfolio');
    await doing(() => {
      page.desk.start();
    });
    expect(text()).toContain('Loading…');
    await doing(() => page.server.pending('/api/me').answer(undefined));
    expect(text()).toContain('The web service cannot be reached');
  });
});

describe('the bot page', () => {
  async function bot(me: Record<string, unknown> = ME) {
    const page = open('/bot');
    await page.signIn(me);
    return page;
  }
  const made = { username: '1001', key: 'AB3DE5FG7H' };

  it('shows a new key once, and loses it when the page is left', async () => {
    const page = await bot();
    await press(button('Make a key'));
    await page.answer('/api/key', 201, made);
    expect(find('.key').textContent).toBe('AB3DE5FG7H');
    expect(text()).toContain('Username1001');
    expect(window.localStorage).toHaveLength(0);
    expect(window.sessionStorage).toHaveLength(0);
    await page.answer('/api/me', 200, { ...ME, key: true });
    expect(text()).toContain('A key is on.');
    await follow('Portfolio');
    await follow('Your bot');
    expect(text()).not.toContain('AB3DE5FG7H');
  });

  it('forgets the key when told it has been copied', async () => {
    const page = await bot();
    await press(button('Make a key'));
    await page.answer('/api/key', 201, made);
    await press(button('I have copied it'));
    expect(text()).not.toContain('AB3DE5FG7H');
  });

  it('asks before replacing a key that is on', async () => {
    const page = await bot({ ...ME, key: true });
    await press(button('Make a new key'));
    expect(page.server.of('/api/key')).toHaveLength(0);
    await press(button('Keep the old one'));
    await press(button('Make a new key'));
    await press(button('Yes, make a new key'));
    expect(page.server.pending('/api/key').method).toBe('POST');
  });

  it('switches the key off', async () => {
    const page = await bot({ ...ME, key: true });
    await press(button('Switch the key off'));
    expect(page.server.pending('/api/key').method).toBe('DELETE');
    await page.answer('/api/key', 204);
    await page.answer('/api/me', 200, ME);
    expect(text()).toContain('No key is on');
  });

  it('takes the new key off the page when it is switched off', async () => {
    const page = await bot();
    await press(button('Make a key'));
    await page.answer('/api/key', 201, made);
    await press(button('Switch the key off'));
    await page.answer('/api/key', 204);
    expect(text()).not.toContain('AB3DE5FG7H');
  });

  it('says why a key could not be made', async () => {
    const page = await bot();
    await press(button('Make a key'));
    await page.answer('/api/key', 429, { error: 'too_fast' });
    expect(find('[role="alert"]').textContent).toContain('10 orders');
  });

  it('explains how a bot connects', async () => {
    await bot();
    expect(text()).toContain('port 7900');
    expect(text()).toContain('SoupBinTCP');
    expect(text()).toContain('account number (1001)');
  });
});

describe('the three machines', () => {
  const A = { name: 'A', state: 'leader', term: 3, saved: 1_200, confirmed: 1_199, behind: 0 };
  const B = { name: 'B', state: 'follower', term: 3, saved: 1_100, confirmed: 1_100, behind: 100 };
  const C = { name: 'C', state: 'silent' };
  const three = { watching: true, trading: true, machines: [A, B, C], takeover: null };

  function watch() {
    window.history.replaceState(null, '', '/machines');
    const kit = testDesk();
    const server = fakeHttp();
    const clock = fakeClock();
    const machines = createMachines(server.http, clock.delay);
    act(() => {
      root.render(
        <App source={fakeSource().source} desk={kit.desk} quotes={undefined} machines={machines} />,
      );
    });
    const answer = (status: number, body?: unknown) =>
      doing(() => server.pending('/api/machines').answer(status, body));
    const next = () => doing(() => clock.pass(ASK_EVERY_MS));
    return { server, clock, answer, next };
  }

  const cards = () => all('.machine').map((card) => card.textContent);
  const verdict = () => find('.verdict').textContent;

  it('shows what each machine does and how far it has got, without a login', async () => {
    const page = watch();
    expect(verdict()).toBe('Loading…');

    await page.answer(200, three);

    expect(document.title).toBe('Openbell · three machines');
    expect(find('h1').textContent).toBe('The three machines');
    expect(verdict()).toContain('The exchange is trading.');
    expect(verdict()).toContain('No takeover seen');
    expect(cards()).toEqual([
      'Machine A★ LeadsTerm3Last saved message1,200Last confirmed message1,199The others are measured against it',
      'Machine B● FollowsTerm3Last saved message1,100Last confirmed message1,100100 messages behind the leader',
      'Machine C✕ Does not answer',
    ]);
    expect(find('.machine [aria-hidden]').textContent).toBe('★');
    expect(text()).toContain('two of the three machines have saved it');
    expect(text()).toContain('on a frozen one they wait about 3 seconds');
    expect(all('.machines button')).toHaveLength(0);
  });

  it('follows a takeover, announcing it without announcing every number', async () => {
    const page = watch();
    await page.answer(200, three);
    await page.next();

    await page.answer(200, {
      watching: true,
      trading: true,
      machines: [{ name: 'A', state: 'silent' }, { ...B, state: 'leader', behind: 0 }, C],
      takeover: { from: 'A', to: 'B', took_ms: 640, at: 0 },
    });

    expect(find('.verdict').getAttribute('role')).toBe('status');
    expect(verdict()).toContain('from machine A to machine B, in 0.6 seconds');
    expect(find('.machine-list').closest('[role="status"], [aria-live]')).toBeNull();
    expect(cards()[0]).toBe('Machine A✕ Does not answer');
    expect(cards()[1]).toContain('★ Leads');
  });

  it('says so when there is one machine, and draws no empty boxes', async () => {
    const page = watch();

    await page.answer(200, { watching: false });

    expect(verdict()).toContain('There are not three machines to watch');
    expect(verdict()).toContain('./scripts/market.sh --machines');
    expect(all('.machine')).toHaveLength(0);
  });

  it('says when the web service cannot be reached, and takes the numbers away', async () => {
    const page = watch();
    await page.answer(200, three);
    await page.next();

    await page.answer(502);

    expect(verdict()).toContain('The web service cannot be reached');
    expect(all('.machine')).toHaveLength(0);
  });

  it('is reached from the top of every page, and stops asking once left', async () => {
    const page = watch();
    await page.answer(200, three);
    expect(find('nav a[aria-current="page"]').textContent).toBe('Machines');

    await follow('Your bot');
    await page.next();
    await page.next();

    expect(page.server.requests).toHaveLength(1);
  });
});
