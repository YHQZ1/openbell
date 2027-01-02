import type { Delay } from '../market/serviceSource';
import type { Http } from './http';
import { parseMachines, type Machines } from './parse';

export const ASK_EVERY_MS = 500;
export const STALE_AFTER_MS = 3_000;

export type MachinesState = Machines | { readonly kind: 'loading' | 'unreachable' };

export interface MachinesStore {
  read(): MachinesState;
  subscribe(listener: () => void): () => void;
}

const LOADING: MachinesState = { kind: 'loading' };
const UNREACHABLE: MachinesState = { kind: 'unreachable' };

export function createMachines(http: Http, delay: Delay): MachinesStore {
  let state = LOADING;
  let watching = 0;
  const listeners = new Set<() => void>();

  function set(next: MachinesState) {
    state = next;
    for (const listener of listeners) listener();
  }

  function ask(mine: number) {
    if (mine !== watching) return;
    let answered = false;
    delay(STALE_AFTER_MS, () => {
      if (!answered && mine === watching) set(UNREACHABLE);
    });
    void http('GET', '/api/machines').then((answer) => {
      answered = true;
      if (mine !== watching) return;
      set((answer?.status === 200 ? parseMachines(answer.body) : undefined) ?? UNREACHABLE);
      delay(ASK_EVERY_MS, () => {
        ask(mine);
      });
    });
  }

  return {
    read: () => state,
    subscribe(listener) {
      listeners.add(listener);
      if (listeners.size === 1) ask(watching);
      return () => {
        listeners.delete(listener);
        if (listeners.size > 0) return;
        watching += 1;
        state = LOADING;
      };
    },
  };
}
