import type { MarketSource, MarketState } from '../market/types';
import { formatChange, formatClock, formatDate, formatPrice } from './format';

export const MISSING = '—';

export function badge(kind: MarketSource['kind']): string {
  return kind === 'simulated' ? 'Simulated data' : 'Nasdaq replay';
}

export function dateText(date: string | undefined): string {
  return date === undefined ? 'date unknown' : formatDate(date);
}

export function connectionText(connection: MarketState['connection']): string {
  return { connecting: 'Connecting…', live: 'Live', disconnected: 'Disconnected' }[connection];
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
  const parts: string[] = [];
  if (state.status === 'seeking') parts.push('Reading ahead to the start time');
  if (state.status === 'finished') parts.push('End of the recording');
  if (state.status === 'cut-off') parts.push('The file is cut off here');
  if (state.status === 'failed') parts.push('The file could not be read');
  if (state.faults > 0) {
    const count = state.faults.toLocaleString('en-US');
    parts.push(`${count} messages did not fit, so the book may be wrong`);
  }
  if (state.problem !== undefined) parts.push(state.problem);
  return parts.join(' · ');
}
