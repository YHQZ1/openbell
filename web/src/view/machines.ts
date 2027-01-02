import type { Machine, Takeover } from '../account/parse';
import { formatShares } from './format';

export const WHY =
  'An order is confirmed only after two of the three machines have saved it. So any one can be lost without losing a confirmed order, and two that cannot reach each other can never both go on confirming.';

export const STATES: Record<Machine['state'], { readonly mark: string; readonly word: string }> = {
  leader: { mark: '★', word: 'Leads' },
  follower: { mark: '●', word: 'Follows' },
  silent: { mark: '✕', word: 'Does not answer' },
};

export function tradingText(trading: boolean, machines: readonly Machine[]): string {
  if (trading) return 'The exchange is trading.';
  const leader = machines.find((machine) => machine.state === 'leader');
  if (leader) return `Not trading yet: machine ${leader.name} has just taken the lead.`;
  const answering = machines.filter((machine) => machine.state !== 'silent').length;
  if (answering < 2) return 'Not trading: it takes two machines, and fewer than two answer.';
  return 'Not trading: no machine leads right now.';
}

export function takeoverText(takeover: Takeover | undefined): string {
  if (!takeover) return 'No takeover seen since the web service started.';
  const seconds = (takeover.tookMs / 1_000).toFixed(1);
  const at = new Date(takeover.at).toLocaleTimeString('en-GB');
  return `Last takeover: from machine ${takeover.from} to machine ${takeover.to}, in ${seconds} seconds, at ${at}.`;
}

export function behindText(machine: Exclude<Machine, { state: 'silent' }>): string {
  if (machine.state === 'leader') return 'The others are measured against it';
  if (machine.behind === undefined) return 'No leader to compare with';
  if (machine.behind === 0) return 'Level with the leader';
  const messages = machine.behind === 1 ? 'message' : 'messages';
  return `${formatShares(machine.behind)} ${messages} behind the leader`;
}
