import type { Connect, Delay } from '../market/serviceSource';
import { parseMessage } from '../market/wire';

export const QUOTE_PATIENCE_MS = 3_000;
export const QUOTE_EVERY_MS = 2_000;

export interface Quotes {
  price(symbol: string): Promise<number | undefined>;
  readonly delay: Delay;
}

export function createQuotes(connect: Connect, delay: Delay): Quotes {
  return {
    delay,
    price(symbol) {
      return new Promise((resolve) => {
        let settled = false;
        let live = false;
        const finish = (price: number | undefined) => {
          if (settled) return;
          settled = true;
          socket.close();
          resolve(price);
        };
        const socket = connect({
          message(data) {
            const message = parseMessage(data);
            if (message?.type === 'feed') live = message.state === 'live';
            if (message?.type === 'instruments') {
              if (!message.symbols.includes(symbol)) finish(undefined);
              else socket.send(JSON.stringify({ v: 1, type: 'select', symbol }));
            }
            if (message?.type === 'update' && message.symbol === symbol && live) {
              finish(message.last);
            }
          },
          closed() {
            finish(undefined);
          },
        });
        delay(QUOTE_PATIENCE_MS, () => {
          finish(undefined);
        });
      });
    },
  };
}
