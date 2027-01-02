import { describe, expect, it } from 'vitest';
import type { Machine } from '../account/parse';
import { behindText, takeoverText, tradingText } from './machines';

const up = (name: 'A' | 'B' | 'C', state: 'leader' | 'follower', behind?: number): Machine => ({
  name,
  state,
  term: 3,
  saved: 100,
  confirmed: 100,
  behind,
});
const down = (name: 'A' | 'B' | 'C'): Machine => ({ name, state: 'silent' });

describe('words about the machines', () => {
  it.each([
    [true, [up('A', 'leader'), up('B', 'follower'), down('C')], 'The exchange is trading.'],
    [
      false,
      [down('A'), up('B', 'leader'), up('C', 'follower')],
      'Not trading yet: machine B has just taken the lead.',
    ],
    [
      false,
      [down('A'), down('B'), up('C', 'follower')],
      'Not trading: it takes two machines, and fewer than two answer.',
    ],
    [
      false,
      [down('A'), up('B', 'follower'), up('C', 'follower')],
      'Not trading: no machine leads right now.',
    ],
  ])('say whether it trades (%s)', (trading, machines, said) => {
    expect(tradingText(trading, machines)).toBe(said);
  });

  it('say from whom to whom, how long and when the last takeover was', () => {
    const at = new Date(2027, 0, 2, 14, 32, 5).getTime();
    expect(takeoverText({ from: 'A', to: 'B', tookMs: 749, at })).toBe(
      'Last takeover: from machine A to machine B, in 0.7 seconds, at 14:32:05.',
    );
    expect(takeoverText(undefined)).toBe('No takeover seen since the web service started.');
  });

  it.each([
    ['leader', 0, 'The others are measured against it'],
    ['follower', 0, 'Level with the leader'],
    ['follower', 1, '1 message behind the leader'],
    ['follower', 12_345, '12,345 messages behind the leader'],
    ['follower', undefined, 'No leader to compare with'],
  ] as const)('say how far behind a %s is by %s', (state, behind, said) => {
    const machine = up('A', state, behind);
    if (machine.state === 'silent') throw new Error('it answers');
    expect(behindText(machine)).toBe(said);
  });
});
