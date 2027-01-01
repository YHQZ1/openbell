import type { Side } from '../market/types';

export function takerMark(taker: Side | undefined): string {
  if (taker === undefined) return '◆';
  return taker === 'buy' ? '▲' : '▼';
}
