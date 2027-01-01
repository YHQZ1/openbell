import { useSyncExternalStore } from 'react';
import type { Desk, DeskState } from '../account/desk';

export function useDesk<T>(desk: Desk, pick: (state: DeskState) => T): T {
  const snapshot = () => pick(desk.read());
  return useSyncExternalStore((listener) => desk.subscribe(listener), snapshot, snapshot);
}
