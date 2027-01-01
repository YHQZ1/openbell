import { useEffect, useState } from 'react';
import { QUOTE_EVERY_MS, type Quotes } from '../account/quotes';

export function usePrices(
  quotes: Quotes | undefined,
  symbols: readonly string[],
): ReadonlyMap<string, number> {
  const [prices, setPrices] = useState<ReadonlyMap<string, number>>(new Map());
  const wanted = [...new Set(symbols)].sort().join(',');

  useEffect(() => {
    if (!quotes || wanted === '') return;
    let stopped = false;
    const ask = async () => {
      const names = wanted.split(',');
      const found = await Promise.all(names.map((name) => quotes.price(name)));
      if (stopped) return;
      setPrices((old) => {
        const next = new Map(old);
        names.forEach((name, index) => {
          const price = found[index];
          if (price !== undefined) next.set(name, price);
        });
        return next;
      });
      quotes.delay(QUOTE_EVERY_MS, () => {
        if (!stopped) void ask();
      });
    };
    void ask();
    return () => {
      stopped = true;
    };
  }, [quotes, wanted]);

  return prices;
}
