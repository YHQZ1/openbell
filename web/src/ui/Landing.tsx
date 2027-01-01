import { useEffect } from 'react';
import type { Desk } from '../account/desk';
import type { MarketSource } from '../market/types';
import { LandingBook } from './LandingBook';
import { Link } from './Link';
import { LOGIN_PATH } from './Nav';
import { useDesk } from './useDesk';

export const FACTS = [
  {
    figure: '268,744,780',
    text: 'real Nasdaq messages replayed, all parsed and none refused',
  },
  {
    figure: '1,500 kills',
    text: 'of the exchange program under load, and no confirmed order lost',
  },
  {
    figure: '300,000 a second',
    text: 'new orders kept up with, in 5-second runs on one laptop',
  },
];

interface Props {
  readonly desk: Desk;
  readonly source: MarketSource;
}

export function Landing({ desk, source }: Props) {
  const session = useDesk(desk, (state) => state.session.kind);
  useEffect(() => {
    document.title = 'Openbell';
  }, []);

  return (
    <div className="landing">
      <div className="hero">
        <h1>
          A working stock exchange,
          <br />
          built in the open.
        </h1>
        <div className="pitch">
          <p className="muted">
            Trade made-up companies with $100,000 of play money, or connect a bot you wrote
            yourself.
          </p>
          <div className="actions">
            <Link to="/market" className="button big fill">
              Watch the market
            </Link>
            {session === 'out' && (
              <a className="button big" href={LOGIN_PATH}>
                Log in with GitHub
              </a>
            )}
            {session === 'in' && (
              <Link to="/portfolio" className="button big">
                Your portfolio
              </Link>
            )}
          </div>
          {session === 'unreachable' && (
            <p className="muted small">Logging in is unavailable right now.</p>
          )}
        </div>
      </div>
      <LandingBook source={source} />
      <ul className="facts">
        {FACTS.map((fact) => (
          <li key={fact.figure}>
            <b>{fact.figure}</b>
            <span className="muted">{fact.text}</span>
          </li>
        ))}
      </ul>
    </div>
  );
}
