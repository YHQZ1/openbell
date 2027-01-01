import type { Instrument } from '../market/types';

export function matching(instruments: readonly Instrument[], query: string): Instrument[] {
  const wanted = query.trim().toLowerCase();
  const starts = instruments.filter((i) => i.symbol.toLowerCase().startsWith(wanted));
  const named = instruments.filter(
    (i) => !starts.includes(i) && i.name.toLowerCase().includes(wanted),
  );
  return [...starts, ...named];
}

export function moveHighlight(current: number, key: string, count: number): number {
  if (count === 0) return 0;
  if (key === 'ArrowDown') return (current + 1) % count;
  if (key === 'ArrowUp') return (current + count - 1) % count;
  if (key === 'Home') return 0;
  if (key === 'End') return count - 1;
  return current;
}
