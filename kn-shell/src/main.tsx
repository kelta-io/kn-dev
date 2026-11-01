// The entry module (spec p1/11 → Boot). The Trusted Types policy is registered before any other
// module runs; the boot (src/boot/) replaces the empty root in the next change.
import './boot/policy.ts';
import { StrictMode } from 'react';
import { createRoot } from 'react-dom/client';

const container = document.getElementById('root');
if (container !== null) {
  createRoot(container).render(<StrictMode />);
  document.getElementById('kn-start-notice')?.remove();
}
