import type { Book, Level, Session } from '../market/types';

export interface BookRow extends Level {
  readonly fraction: number;
}

export interface BookView {
  readonly bids: readonly BookRow[];
  readonly asks: readonly BookRow[];
  readonly spread: number | undefined;
}

export function bookView(book: Book, rows: number): BookView {
  const bids = book.bids.slice(0, rows);
  const asks = book.asks.slice(0, rows);
  const largest = Math.max(1, ...bids.map((l) => l.shares), ...asks.map((l) => l.shares));
  const withFraction = (level: Level) => ({ ...level, fraction: level.shares / largest });
  const bestBid = bids[0];
  const bestAsk = asks[0];
  return {
    bids: bids.map(withFraction),
    asks: asks.map(withFraction),
    spread: bestBid && bestAsk ? bestAsk.price - bestBid.price : undefined,
  };
}

export function dayFraction(time: number, session: Session): number {
  const fraction = (time - session.open) / (session.close - session.open);
  return Math.max(0, Math.min(1, fraction));
}
