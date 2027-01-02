import { StrictMode } from 'react';
import { createRoot } from 'react-dom/client';
import { newClickId } from './account/click';
import { createDesk } from './account/desk';
import { browserHttp } from './account/http';
import { createMachines } from './account/machines';
import { createQuotes } from './account/quotes';
import { browserFrames } from './market/browserFrames';
import { browserDelay, browserSocket } from './market/browserSocket';
import { chooseSource } from './market/chooseSource';
import { createLiveSource, createReplaySource } from './market/serviceSource';
import { createSimulatedSource } from './market/simulatedSource';
import { App } from './ui/App';
import { COLORS } from './view/colors';
import { faviconUrl } from './view/logo';
import './styles.css';

const SEED = 2027;

const root = document.getElementById('root');
if (!root) throw new Error('missing root element');

for (const [name, value] of Object.entries(COLORS)) {
  document.documentElement.style.setProperty(`--${name}`, value);
}
document.querySelector('link[rel="icon"]')?.setAttribute('href', faviconUrl());

const choice = chooseSource(import.meta.env.VITE_MARKET_SOURCE, import.meta.env.VITE_MARKET_URL);
function createSource() {
  if (choice.kind === 'simulated') return createSimulatedSource(SEED, browserFrames);
  const create = choice.kind === 'live' ? createLiveSource : createReplaySource;
  return create(browserSocket(choice.url), browserDelay);
}

const source = createSource();
const desk = createDesk({
  http: browserHttp,
  connect: browserSocket(`${window.location.origin.replace(/^http/, 'ws')}/api/live`),
  delay: browserDelay,
  clickId: () => newClickId(),
});
const quotes =
  choice.kind === 'live' ? createQuotes(browserSocket(choice.url), browserDelay) : undefined;
desk.start();
const machines = createMachines(browserHttp, browserDelay);

createRoot(root).render(
  <StrictMode>
    <App source={source} desk={desk} quotes={quotes} machines={machines} />
  </StrictMode>,
);
