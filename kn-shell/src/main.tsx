// The entry module (spec p1/11 → Boot). The Trusted Types policy is registered before any other
// module runs; the stored theme mode is applied before the first render (R31).
import './boot/policy.ts';
import './styles.css';
import { StrictMode } from 'react';
import { createRoot } from 'react-dom/client';
import { App } from './app/App.tsx';
import { browserDeps } from './app/deps.ts';
import { applyStoredThemeMode } from './theme/mode.ts';

applyStoredThemeMode();

const container = document.getElementById('root');
if (container !== null) {
  createRoot(container).render(
    <StrictMode>
      <App deps={browserDeps()} />
    </StrictMode>,
  );
}
