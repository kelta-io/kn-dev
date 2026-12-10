// @vitest-environment node
// The setup contracts' lazy import as Vite's dev server serves it (`pnpm dev`). The dev server
// answers a JSON import as a JavaScript module (`export default JSON.parse(…)`), so the import it
// rewrites must carry no `type: 'json'` attribute: the browser refuses a JavaScript answer under
// one, and every view stayed on its skeleton. The build is `pnpm run build` (check-bundles).
import { dirname } from 'node:path';
import { fileURLToPath } from 'node:url';
import { createServer, type ViteDevServer } from 'vite';
import { afterAll, beforeAll, describe, expect, it } from 'vitest';

const root = dirname(dirname(dirname(fileURLToPath(import.meta.url))));
let server: ViteDevServer;

beforeAll(async () => {
  server = await createServer({
    root,
    configFile: false,
    logLevel: 'silent',
    server: { middlewareMode: true, hmr: false, ws: false },
    optimizeDeps: { noDiscovery: true, include: [] },
  });
});

afterAll(async () => {
  await server?.close();
});

describe('views/setup-compiled.json in dev', () => {
  it('the provider imports it with no import attribute', async () => {
    const served = await server.transformRequest('/src/views/CoreRuntimeProvider.tsx');
    const code = served?.code ?? '';
    const call = code.match(/import\(\s*["'][^"']*setup-compiled\.json[^"']*["']\s*(,[^)]*)?\)/);
    expect(call, 'the lazy import of setup-compiled.json').not.toBeNull();
    expect(call?.[1]).toBeUndefined();
  });

  it('the dev server serves it as a JavaScript module', async () => {
    const served = await server.transformRequest('/src/views/setup-compiled.json?import');
    expect(served?.code).toMatch(/^export default /);
  });
});
