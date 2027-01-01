import type { Instrument } from '../market/types';

export interface Matches {
  readonly shown: readonly Instrument[];
  readonly total: number;
}

export function matching(
  instruments: readonly Instrument[],
  query: string,
  limit: number,
): Matches {
  const wanted = query.trim().toLowerCase();
  const starts: Instrument[] = [];
  const named: Instrument[] = [];
  for (const instrument of instruments) {
    if (instrument.symbol.toLowerCase().startsWith(wanted)) starts.push(instrument);
    else if (instrument.name?.toLowerCase().includes(wanted)) named.push(instrument);
  }
  return {
    shown: [...starts.slice(0, limit), ...named.slice(0, Math.max(0, limit - starts.length))],
    total: starts.length + named.length,
  };
}

export function moveHighlight(
  current: number,
  key: 'ArrowDown' | 'ArrowUp',
  count: number,
): number {
  if (count === 0) return 0;
  return (current + (key === 'ArrowDown' ? 1 : count - 1)) % count;
}

export function searchText(typed: string): string {
  return typed.replaceAll('/', '');
}
