// The entry module (spec p1/11 → Boot). The Trusted Types policy is registered before any other
// module runs; the cached theme mode and the workspace's last theme are applied before the first
// render (R31; kn-dev spec p2/23 → First paint).
import './boot/policy.ts';
import './styles.css';
import { StrictMode } from 'react';
import { createRoot } from 'react-dom/client';
import { App } from './app/App.tsx';
import { browserDeps } from './app/deps.ts';
import { applyFirstPaint } from './theme/firstPaint.ts';

applyFirstPaint();

const container = document.getElementById('root');
if (container !== null) {
  createRoot(container).render(
    <StrictMode>
      <App deps={browserDeps()} />
    </StrictMode>,
  );
}
