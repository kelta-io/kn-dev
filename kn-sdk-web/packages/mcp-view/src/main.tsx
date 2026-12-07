/**
 * The view app's entry (kn-dev spec p8/08 R7, R8): the UI core's WASM is in the document deflated
 * (raw) and base64-encoded (`#kn-ui-core-wasm`), inflated here before the core starts, the client settings' defaults as JSON (`#kn-client-settings`); the
 * host channel is the parent window. Nothing is fetched and nothing is stored.
 */
import { createRoot } from 'react-dom/client';
import { App } from './app.tsx';
import { windowBridge } from './bridge.ts';
import { installIconSheet } from './icon-sheet.ts';
import './view.css';

async function inflate(base64: string): Promise<Uint8Array> {
  const text = atob(base64.replace(/\s+/g, ''));
  const bytes = new Uint8Array(text.length);
  for (let index = 0; index < text.length; index++) bytes[index] = text.charCodeAt(index);
  const body = new Response(bytes).body;
  if (body === null) throw new Error('the UI core is empty');
  return new Uint8Array(await new Response(body.pipeThrough(new DecompressionStream('deflate-raw'))).arrayBuffer());
}

const settings = JSON.parse(document.getElementById('kn-client-settings')?.textContent ?? '{}') as Record<
  string,
  unknown
>;
// The icon set's inline sheet (kn-dev spec p8/14 R9), inflated once; icons draw as it lands.
void installIconSheet(document.getElementById('kn-icon-sheet')?.textContent ?? '');
const root = document.getElementById('kn-view');
// A core that does not inflate (no `DecompressionStream`, damaged bytes) is a core that cannot
// load: the app still mounts, joins the host and shows its error state (kn-dev spec p8/08 R6a).
const wasm = inflate(document.getElementById('kn-ui-core-wasm')?.textContent ?? '').catch(() => new Uint8Array());
if (root !== null) {
  void wasm.then((bytes) =>
    createRoot(root).render(
      <App
        bridge={windowBridge(window)}
        wasm={bytes}
        settings={settings}
        width={() => document.documentElement.clientWidth}
        applyTheme={(theme) => {
          document.documentElement.dataset.theme = theme;
        }}
      />,
    ),
  );
}
