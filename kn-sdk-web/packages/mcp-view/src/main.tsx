/**
 * The view app's entry (kn-dev spec p8/08 R7, R8): the UI core's WASM is in the document as
 * base64 (`#kn-ui-core-wasm`), the client settings' defaults as JSON (`#kn-client-settings`); the
 * host channel is the parent window. Nothing is fetched and nothing is stored.
 */
import { createRoot } from 'react-dom/client';
import { App } from './app.tsx';
import { windowBridge } from './bridge.ts';
import { installIconSheet } from './icon-sheet.ts';
import './view.css';

function decode(base64: string): Uint8Array {
  const text = atob(base64.replace(/\s+/g, ''));
  const bytes = new Uint8Array(text.length);
  for (let index = 0; index < text.length; index++) bytes[index] = text.charCodeAt(index);
  return bytes;
}

const wasm = decode(document.getElementById('kn-ui-core-wasm')?.textContent ?? '');
const settings = JSON.parse(document.getElementById('kn-client-settings')?.textContent ?? '{}') as Record<
  string,
  unknown
>;
// The icon set's inline sheet (kn-dev spec p8/14 R9), inflated once; icons draw as it lands.
void installIconSheet(document.getElementById('kn-icon-sheet')?.textContent ?? '');
const root = document.getElementById('kn-view');
if (root !== null) {
  createRoot(root).render(
    <App
      bridge={windowBridge(window)}
      wasm={wasm}
      settings={settings}
      width={() => document.documentElement.clientWidth}
      applyTheme={(theme) => {
        document.documentElement.dataset.theme = theme;
      }}
    />,
  );
}
