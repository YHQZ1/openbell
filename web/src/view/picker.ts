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

export function moveHighlight(current: number, key: string, count: number): number {
  if (count === 0) return 0;
  if (key === 'ArrowDown') return (current + 1) % count;
  if (key === 'ArrowUp') return (current + count - 1) % count;
  if (key === 'Home') return 0;
  if (key === 'End') return count - 1;
  return current;
}
