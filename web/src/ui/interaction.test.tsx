import { act } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { MarketSource, MarketState } from '../market/types';
import { Terminal } from './Terminal';
import { testDesk } from '../account/testKit';

const started: MarketState = {
  connection: 'live',
  problem: undefined,
  date: '2019-07-30',
  instruments: [{ symbol: 'AAPL' }, { symbol: 'MSFT' }],
  symbol: 'AAPL',
  time: 14_400_000,
  paused: false,
  speed: 1,
  status: 'playing',
  faults: 0,
  lastPrice: 2_000_100,
  book: {
    bids: [
      { price: 1_999_900, shares: 400 },
      { price: 1_999_800, shares: 100 },
    ],
    asks: [{ price: 2_000_100, shares: 1_300 }],
  },
  trades: [
    { id: 3, time: 14_402_000, price: 2_000_000, shares: 2, taker: undefined },
    { id: 2, time: 14_401_000, price: 2_000_100, shares: 1_200, taker: 'buy' },
    { id: 1, time: 14_400_000, price: 1_999_900, shares: 40, taker: 'sell' },
  ],
  history: { first: 0, end: 0, at: () => undefined },
};

function open(changes: Partial<MarketState> = {}, kind: MarketSource['kind'] = 'recorded') {
  let state = { ...started, ...changes };
  const listeners = new Set<() => void>();
  const source = {
    kind,
    day: kind === 'live' ? undefined : { start: 3 * 3_600_000, end: 20 * 3_600_000 },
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
  act(() => {
    root.render(<Terminal desk={testDesk().desk} source={source} />);
  });
  return {
    source,
    listeners,
    change: (next: Partial<MarketState>) => {
      act(() => {
        state = { ...state, ...next };
        for (const listener of listeners) listener();
      });
    },
  };
}

function find(selector: string): HTMLElement {
  const found = document.querySelector<HTMLElement>(selector);
  if (!found) throw new Error(`nothing matches ${selector}`);
  return found;
}

function button(label: string): HTMLButtonElement {
  const found = [...document.querySelectorAll('button')].find((b) => b.textContent === label);
  if (!found) throw new Error(`no button ${label}`);
  return found;
}

function click(element: HTMLElement) {
  act(() => {
    element.click();
  });
}

function press(key: string, target: EventTarget = document.body, more: KeyboardEventInit = {}) {
  const event = new KeyboardEvent('keydown', { key, bubbles: true, cancelable: true, ...more });
  act(() => {
    target.dispatchEvent(event);
  });
  return event;
}

function type(text: string) {
  const input = find('.picker input') as HTMLInputElement;
  act(() => {
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')?.set?.call(input, text);
    input.dispatchEvent(new Event('input', { bubbles: true }));
  });
  return input;
}

function shown(table: string): string[][] {
  return [...document.querySelectorAll<HTMLElement>(`${table} .row`)]
    .filter((row) => row.style.visibility === 'visible')
    .map((row) => [...row.children].map((cell) => cell.textContent));
}

const options = () =>
  [...document.querySelectorAll('[role="option"]')].map((option) => option.textContent);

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
  vi.unstubAllGlobals();
});

describe('what the screen paints', () => {
  it('shows each side of the book, best price first, and the spread', () => {
    open();
    expect(shown('.bids')).toEqual([
      ['199.99', '400'],
      ['199.98', '100'],
    ]);
    expect(shown('.asks')).toEqual([['200.01', '1,300']]);
    expect(find('.spread').textContent).toContain('Spread 0.02');
  });

  it('clears levels that are gone and follows new prices', () => {
    const { change } = open();
    change({ book: { bids: [], asks: [{ price: 2_000_200, shares: 5 }] }, lastPrice: 2_000_200 });
    expect(shown('.bids')).toEqual([]);
    expect(shown('.asks')).toEqual([['200.02', '5']]);
    expect(find('.spread').textContent).toContain('Spread —');
    expect(find('.last-price').textContent).toBe('200.02');
  });

  it('marks who took each trade', () => {
    open();
    expect(shown('.trade-list')).toEqual([
      ['04:00:02', '◆ 200.00', '2'],
      ['04:00:01', '▲ 200.01', '1,200'],
      ['04:00:00', '▼ 199.99', '40'],
    ]);
  });

  it('moves the clock and the timeline', () => {
    const { change } = open();
    change({ time: 11.5 * 3_600_000 });
    expect(find('.clock').textContent).toBe('11:30:00');
    expect(find('.timeline').getAttribute('aria-valuenow')).toBe('50');
    expect(find('.timeline').getAttribute('aria-valuetext')).toBe('11:30:00');
  });

  it('stops listening when the screen closes', () => {
    const { listeners } = open();
    expect(listeners.size).toBeGreaterThan(0);
    act(() => {
      root.render(null);
    });
    expect(listeners.size).toBe(0);
  });
});

describe('controls', () => {
  it('pauses, continues, changes speed and restarts', () => {
    const { source, change } = open();
    click(button('❚❚ Pause'));
    expect(source.setPaused).toHaveBeenLastCalledWith(true);
    change({ paused: true });
    click(button('▶ Play'));
    expect(source.setPaused).toHaveBeenLastCalledWith(false);
    click(button('100×'));
    expect(source.setSpeed).toHaveBeenCalledWith(100);
    click(button('Restart'));
    expect(source.restart).toHaveBeenCalledTimes(1);
  });

  it('replays the day when the file is over', () => {
    const { source } = open({ status: 'finished' });
    click(button('Replay day'));
    expect(source.restart).toHaveBeenCalledTimes(1);
    expect(source.setPaused).not.toHaveBeenCalled();
  });

  it('pauses with the space bar, and leaves other keys alone', () => {
    const { source } = open();
    expect(press(' ').defaultPrevented).toBe(true);
    expect(source.setPaused).toHaveBeenCalledWith(true);
    expect(press('a').defaultPrevented).toBe(false);
    press(' ', document.body, { ctrlKey: true });
    expect(source.setPaused).toHaveBeenCalledTimes(1);
  });

  it('leaves the space bar alone on a live market, which cannot be paused', () => {
    const { source } = open({ exchange: 'live' }, 'live');
    expect(press(' ').defaultPrevented).toBe(false);
    expect(source.setPaused).not.toHaveBeenCalled();
    expect(press('/').defaultPrevented).toBe(true);
    expect(document.title).toBe('Openbell · live market');
  });

  it('dims the book while the exchange is away and restores it after', () => {
    const { change } = open({ exchange: 'live' }, 'live');
    const main = find('main');
    expect(main.classList.contains('stale')).toBe(false);
    change({ exchange: 'lost' });
    expect(main.classList.contains('stale')).toBe(true);
    expect(find('.connection').textContent).toBe('Exchange lost');
    change({ exchange: 'back' });
    expect(main.classList.contains('stale')).toBe(false);
    expect(find('.notice').textContent).toBe('The exchange is back');
  });

  it('lets space press a button reached with the keyboard, but not one that was clicked', () => {
    const { source } = open();
    press('Tab');
    press(' ', button('10×'));
    expect(source.setPaused).not.toHaveBeenCalled();
    act(() => {
      button('10×').dispatchEvent(new Event('pointerdown', { bubbles: true }));
    });
    press(' ', button('10×'));
    expect(source.setPaused).toHaveBeenCalledTimes(1);
  });
});

describe('picking a stock', () => {
  it('opens with a slash, narrows as you type and chooses with Enter', () => {
    const { source } = open();
    expect(options()).toEqual([]);
    press('/');
    expect(options()).toEqual(['AAPL', 'MSFT']);
    const input = type('/ms');
    expect(input.value).toBe('ms');
    expect(options()).toEqual(['MSFT']);
    press('Enter', input);
    expect(source.select).toHaveBeenCalledWith('MSFT');
    expect(options()).toEqual([]);
  });

  it('moves with the arrow keys', () => {
    const { source } = open();
    click(find('.picker-button'));
    const input = find('.picker input');
    press('ArrowDown', input);
    expect(find('[aria-selected="true"]').textContent).toBe('MSFT');
    press('ArrowUp', input);
    press('ArrowUp', input);
    press('Enter', input);
    expect(source.select).toHaveBeenCalledWith('MSFT');
  });

  it('chooses with a click', () => {
    const { source } = open();
    press('/');
    click(find('#stock-MSFT'));
    expect(source.select).toHaveBeenCalledWith('MSFT');
  });

  it('chooses nothing when nothing matches, and a space there does not pause', () => {
    const { source } = open();
    press('/');
    const input = type('zz');
    press('Enter', input);
    press(' ', input);
    expect(find('.picker').textContent).toContain('No stock matches');
    expect(source.select).not.toHaveBeenCalled();
    expect(source.setPaused).not.toHaveBeenCalled();
  });

  it('stays closed once dismissed without a choice', () => {
    const { change } = open({ symbol: undefined });
    expect(options()).toEqual(['AAPL', 'MSFT']);
    act(() => {
      (find('.picker') as HTMLDialogElement).close();
    });
    change({ time: 14_500_000 });
    expect(options()).toEqual([]);
  });
});
