import type { Exchange, MarketSource, MarketState } from '../market/types';
import { formatChange, formatClock, formatDate, formatPrice } from './format';

export const MISSING = '—';

export function badge(kind: MarketSource['kind']): string {
  return { simulated: 'Simulated data', recorded: 'Nasdaq replay', live: 'Openbell exchange' }[
    kind
  ];
}

export function timeZone(kind: MarketSource['kind']): string {
  return kind === 'live' ? 'UTC' : 'New York';
}

export function nameText(kind: MarketSource['kind'], symbol: string | undefined): string {
  if (symbol === undefined) return '';
  return kind === 'live' ? 'made-up company' : 'no name in file';
}

export function dateText(date: string | undefined): string {
  return date === undefined ? 'date unknown' : formatDate(date);
}

export interface Indicator {
  readonly tone: MarketState['connection'];
  readonly text: string;
}

const SERVICE = { connecting: 'Connecting…', live: 'Live', disconnected: 'Disconnected' } as const;

const EXCHANGE: Record<Exchange, Indicator> = {
  connecting: { tone: 'connecting', text: 'Reaching the exchange…' },
  'catching-up': { tone: 'connecting', text: 'Catching up…' },
  live: { tone: 'live', text: 'Live' },
  back: { tone: 'live', text: 'Live' },
  lost: { tone: 'disconnected', text: 'Exchange lost' },
  broken: { tone: 'disconnected', text: 'Feed stopped' },
};

export function indicator(
  connection: MarketState['connection'],
  exchange: Exchange | undefined,
): Indicator {
  if (connection === 'live' && exchange !== undefined) return EXCHANGE[exchange];
  return { tone: connection, text: SERVICE[connection] };
}

export function isStale(state: MarketState): boolean {
  if (state.exchange === undefined || state.time === undefined) return false;
  return state.connection !== 'live' || !['live', 'back'].includes(state.exchange);
}

export function isOver(status: MarketState['status']): boolean {
  return status === 'finished' || status === 'cut-off' || status === 'failed';
}

export function quote(state: MarketState) {
  const previous = state.instruments.find((i) => i.symbol === state.symbol)?.previousClose;
  const last = state.lastPrice;
  return {
    price: last === undefined ? MISSING : formatPrice(last),
    change:
      previous === undefined
        ? 'no previous close'
        : last === undefined
          ? MISSING
          : formatChange(last, previous),
    known: previous !== undefined,
    clock: state.time === undefined ? MISSING : formatClock(state.time),
  };
}

export function notice(state: MarketState, kind: MarketSource['kind']): string {
  if (kind === 'simulated') return '';
  if (state.connection !== 'live') {
    return state.problem ?? 'Waiting for the market data service';
  }
  const parts = kind === 'live' ? exchangeNotice(state) : recordingNotice(state);
  if (state.faults > 0) {
    const count = state.faults.toLocaleString('en-US');
    parts.push(`${count} messages did not fit, so the book may be wrong`);
  }
  if (state.problem !== undefined) parts.push(state.problem);
  return parts.join(' · ');
}

function recordingNotice(state: MarketState): string[] {
  switch (state.status) {
    case 'seeking':
      return ['Reading ahead to the start time'];
    case 'finished':
      return ['End of the recording'];
    case 'cut-off':
      return ['The file is cut off here'];
    case 'failed':
      return ['The file could not be read'];
    case 'playing':
      return [];
  }
}

function exchangeNotice(state: MarketState): string[] {
  switch (state.exchange) {
    case 'connecting':
      return ['Waiting for the exchange'];
    case 'catching-up':
      return ['Reading what the exchange has already published'];
    case 'lost':
      return ['Lost the connection to the exchange. This is the last book received'];
    case 'back':
      return ['The exchange is back'];
    case 'live':
    case 'broken':
    case undefined:
      return [];
  }
}
