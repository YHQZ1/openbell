export const DEFAULT_URL = 'ws://127.0.0.1:7878/ws';

export type Choice =
  { readonly kind: 'simulated' } | { readonly kind: 'recorded'; readonly url: string };

export function chooseSource(source: string | undefined, url: string | undefined): Choice {
  if (source === undefined || source === '' || source === 'simulated') {
    return { kind: 'simulated' };
  }
  if (source === 'replay')
    return { kind: 'recorded', url: url === undefined || url === '' ? DEFAULT_URL : url };
  throw new Error(`VITE_MARKET_SOURCE must be "simulated" or "replay", not "${source}"`);
}
