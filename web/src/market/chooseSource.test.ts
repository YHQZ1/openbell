import { describe, expect, it } from 'vitest';
import { chooseSource, DEFAULT_URL } from './chooseSource';

describe('choosing the market source', () => {
  it('simulates unless a replay is asked for', () => {
    expect(chooseSource(undefined, undefined)).toEqual({ kind: 'simulated' });
    expect(chooseSource('', 'ws://x')).toEqual({ kind: 'simulated' });
    expect(chooseSource('simulated', undefined)).toEqual({ kind: 'simulated' });
    expect(chooseSource('replay', undefined)).toEqual({ kind: 'recorded', url: DEFAULT_URL });
    expect(chooseSource('live', '')).toEqual({ kind: 'live', url: DEFAULT_URL });
    expect(chooseSource('live', 'ws://127.0.0.1:9000/ws')).toEqual({
      kind: 'live',
      url: 'ws://127.0.0.1:9000/ws',
    });
    expect(chooseSource('replay', 'ws://127.0.0.1:9000/ws')).toEqual({
      kind: 'recorded',
      url: 'ws://127.0.0.1:9000/ws',
    });
  });

  it('refuses a name it does not know rather than showing invented data', () => {
    expect(() => chooseSource('repaly', undefined)).toThrow('repaly');
  });
});
