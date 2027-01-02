import { describe, expect, it } from 'vitest';
import { pageFor } from './router';

describe('addresses', () => {
  it.each([
    ['/', 'landing'],
    ['/market', 'market'],
    ['/market/', 'market'],
    ['/portfolio', 'portfolio'],
    ['/bot', 'bot'],
    ['/machines', 'machines'],
    ['/login-failed', 'login-failed'],
    ['/Market', 'missing'],
    ['/bot/key', 'missing'],
    ['/constructor', 'missing'],
  ])('%s shows %s', (path, page) => {
    expect(pageFor(path)).toBe(page);
  });
});
