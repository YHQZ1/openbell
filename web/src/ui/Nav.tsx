import type { Page } from '../app/router';
import type { Desk } from '../account/desk';
import { Link } from './Link';
import { Logo } from './Logo';
import { useDesk } from './useDesk';

export const LOGIN_PATH = '/auth/login';

const TABS = [
  { page: 'market', to: '/market', label: 'Market' },
  { page: 'portfolio', to: '/portfolio', label: 'Portfolio' },
  { page: 'bot', to: '/bot', label: 'Your bot' },
  { page: 'machines', to: '/machines', label: 'Machines' },
] as const;

export function Nav({ desk, page }: { readonly desk: Desk; readonly page: Page }) {
  const session = useDesk(desk, (state) => state.session);

  return (
    <nav className="nav" aria-label="Openbell">
      <Link to="/" className="brand" current={page === 'landing'}>
        <Logo />
        Openbell
      </Link>
      <div className="tabs">
        {TABS.map((tab) => (
          <Link key={tab.page} to={tab.to} current={page === tab.page}>
            {tab.label}
          </Link>
        ))}
      </div>
      <div className="account">
        {session.kind === 'out' && (
          <a className="button" href={LOGIN_PATH}>
            Log in with GitHub
          </a>
        )}
        {session.kind === 'in' && (
          <>
            <span className="who">{session.me.username}</span>
            <button
              type="button"
              className="quiet"
              onClick={() => {
                void desk.logOut();
              }}
            >
              Log out
            </button>
          </>
        )}
        {session.kind === 'unreachable' && <span className="muted">Login unavailable</span>}
      </div>
    </nav>
  );
}
