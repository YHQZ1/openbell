import { StrictMode } from 'react';
import { createRoot } from 'react-dom/client';
import { browserFrames } from './market/browserFrames';
import { browserDelay, browserSocket } from './market/browserSocket';
import { chooseSource } from './market/chooseSource';
import { createLiveSource, createReplaySource } from './market/serviceSource';
import { createSimulatedSource } from './market/simulatedSource';
import { App } from './ui/App';
import { COLORS } from './view/colors';
import './styles.css';

const SEED = 2027;

const root = document.getElementById('root');
if (!root) throw new Error('missing root element');

for (const [name, value] of Object.entries(COLORS)) {
  document.documentElement.style.setProperty(`--${name}`, value);
}

const choice = chooseSource(import.meta.env.VITE_MARKET_SOURCE, import.meta.env.VITE_MARKET_URL);
function createSource() {
  if (choice.kind === 'simulated') return createSimulatedSource(SEED, browserFrames);
  const create = choice.kind === 'live' ? createLiveSource : createReplaySource;
  return create(browserSocket(choice.url), browserDelay);
}

const source = createSource();

createRoot(root).render(
  <StrictMode>
    <App source={source} />
  </StrictMode>,
);
