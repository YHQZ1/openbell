import { describe, expect, it } from 'vitest';
import { takerMark } from './trade';

describe('trade marks', () => {
  it('tells the three kinds apart without relying on colour', () => {
    expect([takerMark('buy'), takerMark('sell'), takerMark(undefined)]).toEqual(['▲', '▼', '◆']);
  });
});
