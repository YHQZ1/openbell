import { useCallback, useEffect, useSyncExternalStore } from 'react';
import type { MachinesStore } from '../account/machines';
import type { Machine } from '../account/parse';
import { formatShares } from '../view/format';
import { behindText, STATES, takeoverText, tradingText, WHY } from '../view/machines';

export function MachinesPage({ store }: { readonly store: MachinesStore }) {
  const snapshot = () => store.read();
  const subscribe = useCallback((listener: () => void) => store.subscribe(listener), [store]);
  const state = useSyncExternalStore(subscribe, snapshot, snapshot);
  useEffect(() => {
    document.title = 'Openbell · three machines';
  }, []);

  return (
    <div className="machines">
      <h1>The three machines</h1>
      <p className="muted">{WHY}</p>
      <div role="status" className="verdict">
        {state.kind === 'loading' && <p className="muted">Loading…</p>}
        {state.kind === 'unreachable' && (
          <p>
            The web service cannot be reached, so the machines cannot be shown. The page keeps
            trying.
          </p>
        )}
        {state.kind === 'one' && (
          <p>
            There are not three machines to watch here. Start the market with{' '}
            <code>./scripts/market.sh --machines</code> to run three.
          </p>
        )}
        {state.kind === 'three' && (
          <>
            <p className="trading">{tradingText(state.trading, state.machines)}</p>
            <p>{takeoverText(state.takeover)}</p>
          </>
        )}
      </div>
      {state.kind === 'three' && (
        <>
          <ul className="machine-list">
            {state.machines.map((machine) => (
              <Card key={machine.name} machine={machine} />
            ))}
          </ul>
          <p className="muted small">
            A term counts the elections: each new one starts a higher term. A machine that is
            stopped, frozen or cut off looks the same from outside, so the page only says that it
            does not answer.
          </p>
          <p className="muted small">
            A takeover is timed by who leads. Programs connected to a stopped machine move at once,
            but on a frozen one they wait about 3 seconds before they try another.
          </p>
          <p className="muted small">
            To watch a takeover, stop the leader in a terminal. The script that started the machines
            printed the process id of each, and <code>kill</code> with that number stops it.
          </p>
        </>
      )}
    </div>
  );
}

function Card({ machine }: { readonly machine: Machine }) {
  const { mark, word } = STATES[machine.state];
  return (
    <li className={`machine ${machine.state}`}>
      <h2>Machine {machine.name}</h2>
      <p className="role">
        <span aria-hidden="true">{mark}</span> {word}
      </p>
      {machine.state !== 'silent' && (
        <>
          <dl>
            <div>
              <dt>Term</dt>
              <dd>{formatShares(machine.term)}</dd>
            </div>
            <div>
              <dt>Last saved message</dt>
              <dd>{formatShares(machine.saved)}</dd>
            </div>
            <div>
              <dt>Last confirmed message</dt>
              <dd>{formatShares(machine.confirmed)}</dd>
            </div>
          </dl>
          <p className="muted">{behindText(machine)}</p>
        </>
      )}
    </li>
  );
}
