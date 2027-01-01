import { StrictMode } from 'react';
import { createRoot } from 'react-dom/client';
import { browserFrames } from './market/browserFrames';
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

createRoot(root).render(
  <StrictMode>
    <App source={createSimulatedSource(SEED, browserFrames)} />
  </StrictMode>,
);
