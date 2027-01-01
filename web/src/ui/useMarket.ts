import { useEffect, useSyncExternalStore } from 'react';
import type { MarketSource, MarketState } from '../market/types';

export function useMarket<T>(source: MarketSource, pick: (state: MarketState) => T): T {
  const snapshot = () => pick(source.read());
  return useSyncExternalStore(source.subscribe, snapshot, snapshot);
}

export function useFrame(source: MarketSource, draw: (state: MarketState) => void): void {
  useEffect(() => {
    draw(source.read());
    return source.subscribe(() => {
      draw(source.read());
    });
  }, [source, draw]);
}
