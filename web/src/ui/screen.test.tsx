import { renderToStaticMarkup } from 'react-dom/server';
import { describe, expect, it } from 'vitest';
import type { MarketSource, MarketState } from '../market/types';
import { App } from './App';

const started: MarketState = {
  connection: 'live',
  problem: undefined,
  date: '2019-07-30',
  instruments: [{ symbol: 'AAPL' }],
  symbol: 'AAPL',
  time: 14_400_000,
  paused: false,
  speed: 10,
  status: 'playing',
  faults: 0,
  lastPrice: undefined,
  book: { bids: [], asks: [] },
  trades: [],
  history: { first: 0, end: 0, at: () => undefined },
};

function render(changes: Partial<MarketState> = {}, kind: MarketSource['kind'] = 'recorded') {
  const state = { ...started, ...changes };
  const nothing = () => undefined;
  const source: MarketSource = {
    kind,
    day: { start: 3 * 3_600_000, end: 20 * 3_600_000 },
    read: () => state,
    subscribe: () => nothing,
    select: nothing,
    setPaused: nothing,
    setSpeed: nothing,
    restart: nothing,
  };
  return parse(renderToStaticMarkup(<App source={source} />));
}

function parse(markup: string) {
  const buttons = [...markup.matchAll(/<button([^>]*)>(.*?)<\/button>/g)].map(
    ([, attributes = '', inner = '']) => ({
      label: inner.replace(/<[^>]*>/g, ''),
      disabled: attributes.includes('disabled'),
      pressed: attributes.includes('aria-pressed="true"'),
    }),
  );
  const button = (label: string) => buttons.find((found) => found.label === label);
  return { markup, text: markup.replace(/<[^>]*>/g, ' '), button };
}

describe('the screen on recorded data', () => {
  it('says it is a Nasdaq replay of that day and never that it is simulated', () => {
    const { text } = render();
    expect(text).toContain('Nasdaq replay');
    expect(text).toContain('Tue, 30 Jul 2019');
    expect(text).toContain('Live');
    expect(text).toContain('no name in file');
    expect(text).toContain('hidden order, side unknown');
    expect(text).not.toContain('Simulated');
    expect(text).not.toContain('Invented');
  });

  it('labels the timeline with the whole day of the recording', () => {
    const { text } = render();
    expect(text).toContain('03:00');
    expect(text).toContain('20:00');
  });

  it('offers pause, restart and the speeds while connected', () => {
    const page = render();
    expect(page.button('❚❚ Pause')).toMatchObject({ disabled: false });
    expect(page.button('Restart')).toMatchObject({ disabled: false });
    expect(page.button('10×')).toMatchObject({ disabled: false, pressed: true });
    expect(page.button('1×')).toMatchObject({ pressed: false });
    expect(render({ paused: true }).button('▶ Play')).toBeDefined();
  });

  it('turns the controls off and says why when disconnected', () => {
    const page = render({ connection: 'disconnected' });
    for (const label of ['❚❚ Pause', 'Restart', '1×', '10×', '100×']) {
      expect(page.button(label), label).toMatchObject({ disabled: true });
    }
    expect(page.text).toContain('Disconnected');
    expect(page.text).toContain('Waiting for the market data service');
  });

  it('offers to replay when the file is over and says how it ended', () => {
    const page = render({ status: 'cut-off' });
    expect(page.button('Replay day')).toMatchObject({ disabled: false });
    expect(page.button('Restart')).toMatchObject({ disabled: true });
    expect(page.text).toContain('The file is cut off here');
  });

  it('opens the list of stocks until one is chosen', () => {
    const many = Array.from({ length: 2_000 }, (_, index) => ({ symbol: `S${String(index)}` }));
    const page = render({ symbol: undefined, instruments: many });
    expect(page.text).toContain('Choose a stock');
    expect(page.markup.match(/role="option"/g)).toHaveLength(50);
    expect(page.text).toContain('1,950 more');
    expect(page.text).toContain('no company names');
    expect(render().markup).not.toContain('role="option"');
    expect(render({ symbol: undefined, instruments: [] }).markup).not.toContain('<dialog');
  });
});

describe('the screen on simulated data', () => {
  it('says the data is simulated and shows no connection', () => {
    const { text, button } = render({}, 'simulated');
    expect(text).toContain('Simulated data');
    expect(text).not.toContain('Nasdaq');
    expect(text).not.toContain('Live');
    expect(text).not.toContain('hidden order');
    expect(button('Restart')).toBeUndefined();
  });
});
