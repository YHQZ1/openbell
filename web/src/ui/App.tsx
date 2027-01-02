import { useEffect, useRef } from 'react';
import { pageFor, usePath } from '../app/router';
import type { Desk } from '../account/desk';
import type { MachinesStore } from '../account/machines';
import type { Quotes } from '../account/quotes';
import type { MarketSource } from '../market/types';
import { noticeText } from '../view/words';
import { BotPage } from './BotPage';
import { Landing } from './Landing';
import { LoginFailed } from './LoginFailed';
import { MachinesPage } from './MachinesPage';
import { Nav } from './Nav';
import { NotFound } from './NotFound';
import { PortfolioPage } from './PortfolioPage';
import { Terminal } from './Terminal';
import { useDesk } from './useDesk';

interface Props {
  readonly source: MarketSource;
  readonly desk: Desk;
  readonly quotes: Quotes | undefined;
  readonly machines: MachinesStore;
}

export function App({ source, desk, quotes, machines }: Props) {
  const page = pageFor(usePath());
  const notice = useDesk(desk, (state) => state.notice);
  const trouble = useDesk(desk, (state) => state.liveTrouble);
  const content = useRef<HTMLDivElement>(null);
  const first = useRef(page);

  useEffect(() => {
    if (first.current === page) return;
    first.current = page;
    content.current?.focus();
  }, [page]);

  return (
    <div className="shell">
      <Nav desk={desk} page={page} />
      <p className="banner global" role="status">
        {notice !== undefined && noticeText(notice)}
        {trouble &&
          ' Live updates are not getting through. If you have 8 or more pages open, close some.'}
      </p>
      <div ref={content} className={`page on-${page}`} tabIndex={-1}>
        {page === 'landing' && <Landing desk={desk} source={source} />}
        {page === 'market' && <Terminal desk={desk} source={source} />}
        {page === 'portfolio' && <PortfolioPage desk={desk} quotes={quotes} />}
        {page === 'bot' && <BotPage desk={desk} />}
        {page === 'machines' && <MachinesPage store={machines} />}
        {page === 'login-failed' && <LoginFailed />}
        {page === 'missing' && <NotFound />}
      </div>
    </div>
  );
}
