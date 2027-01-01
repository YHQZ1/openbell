import { describe, expect, it } from 'vitest';
import { pageFor } from './router';

describe('addresses', () => {
  it.each([
    ['/', 'landing'],
    ['/market', 'market'],
    ['/market/', 'market'],
    ['/portfolio', 'portfolio'],
    ['/bot', 'bot'],
    ['/Market', 'missing'],
    ['/bot/key', 'missing'],
    ['/constructor', 'missing'],
  ])('%s shows %s', (path, page) => {
    expect(pageFor(path)).toBe(page);
  });
});
