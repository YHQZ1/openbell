import type { ReactNode } from 'react';
import type { Desk } from '../account/desk';
import type { Me } from '../account/types';
import { LOGIN_PATH } from './Nav';
import { useDesk } from './useDesk';

interface Props {
  readonly desk: Desk;
  readonly what: string;
  readonly children: (me: Me) => ReactNode;
}

export function Gate({ desk, what, children }: Props) {
  const session = useDesk(desk, (state) => state.session);
  if (session.kind === 'in') return children(session.me);
  return (
    <div className="message">
      {session.kind === 'loading' && <p className="muted">Loading…</p>}
      {session.kind === 'unreachable' && (
        <p role="status">
          The web service cannot be reached, so {what} cannot be shown. The page keeps trying.
          Watching the market still works.
        </p>
      )}
      {session.kind === 'out' && (
        <>
          <p role="status">
            {session.expired ? 'Your login has expired. ' : ''}Log in to see {what}.
          </p>
          <a className="button fill" href={LOGIN_PATH}>
            Log in with GitHub
          </a>
        </>
      )}
    </div>
  );
}
