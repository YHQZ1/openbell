import { useSyncExternalStore } from 'react';

export type Page =
  'landing' | 'market' | 'portfolio' | 'bot' | 'machines' | 'login-failed' | 'missing';

const PAGES: Record<string, Page> = {
  '/': 'landing',
  '/market': 'market',
  '/portfolio': 'portfolio',
  '/bot': 'bot',
  '/machines': 'machines',
  '/login-failed': 'login-failed',
};

export function pageFor(path: string): Page {
  const trimmed = path.length > 1 && path.endsWith('/') ? path.slice(0, -1) : path;
  return Object.hasOwn(PAGES, trimmed) ? (PAGES[trimmed] ?? 'missing') : 'missing';
}

export function navigate(to: string): void {
  window.history.pushState(null, '', to);
  window.dispatchEvent(new PopStateEvent('popstate'));
}

function subscribe(listener: () => void): () => void {
  window.addEventListener('popstate', listener);
  return () => {
    window.removeEventListener('popstate', listener);
  };
}

export function usePath(): string {
  const path = () => window.location.pathname;
  return useSyncExternalStore(subscribe, path, () => '/market');
}
