import { StrictMode } from 'react';
import { createRoot } from 'react-dom/client';
import { browserFrames } from './market/browserFrames';
import { browserDelay, browserSocket } from './market/browserSocket';
import { chooseSource } from './market/chooseSource';
import { createReplaySource } from './market/replaySource';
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
const source =
  choice.kind === 'recorded'
    ? createReplaySource(browserSocket(choice.url), browserDelay)
    : createSimulatedSource(SEED, browserFrames);

createRoot(root).render(
  <StrictMode>
    <App source={source} />
  </StrictMode>,
);
