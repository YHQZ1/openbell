import { useEffect, useSyncExternalStore } from 'react';
import type { MarketSource, MarketState } from '../market/types';

export function useMarket<T extends string | number | boolean>(
  source: MarketSource,
  pick: (state: MarketState) => T,
): T {
  return useSyncExternalStore(source.subscribe, () => pick(source.read()));
}

export function useFrame(source: MarketSource, draw: (state: MarketState) => void): void {
  useEffect(() => {
    draw(source.read());
    return source.subscribe(() => {
      draw(source.read());
    });
  }, [source, draw]);
}
