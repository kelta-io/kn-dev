// @vitest-environment node
// The realtime socket through Vite's dev server (`pnpm dev`), with the proxy of the shell's own
// `vite.config.ts` over a stand-in edge (its plugins need the built setup bundle). An app view draws only once its watch is acknowledged on that socket
// (kn-dev spec p2/46 R40); Vite leaves an upgrade it does not proxy open and unanswered, so every
// view ended in `VIEW_UNAVAILABLE` with nothing failed in the console.
import { createHash } from 'node:crypto';
import { createServer as createHttpServer, type IncomingMessage, type Server } from 'node:http';
import type { AddressInfo } from 'node:net';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { createServer, loadConfigFromFile, type ViteDevServer } from 'vite';
import { afterAll, beforeAll, expect, it, vi } from 'vitest';
import { REALTIME_PROTOCOL, realtimeUrl } from '../realtime/client.ts';

const root = dirname(dirname(dirname(fileURLToPath(import.meta.url))));
const upgrades: IncomingMessage[] = [];
let edge: Server;
let server: ViteDevServer;

beforeAll(async () => {
  edge = createHttpServer();
  // RFC 6455's opening handshake, and no frame after it.
  edge.on('upgrade', (request, socket) => {
    upgrades.push(request);
    const accept = createHash('sha1')
      .update(`${request.headers['sec-websocket-key']}258EAFA5-E914-47DA-95CA-C5AB0DC85B11`)
      .digest('base64');
    socket.on('error', () => {});
    socket.write(
      `HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: ${accept}\r\nSec-WebSocket-Protocol: ${REALTIME_PROTOCOL}\r\n\r\n`,
    );
  });
  await new Promise<void>((resolve) => edge.listen(0, '127.0.0.1', resolve));
  // The config reads the edge when it is loaded.
  vi.stubEnv('KN_SHELL_DEV_EDGE', `http://127.0.0.1:${(edge.address() as AddressInfo).port}`);
  const loaded = await loadConfigFromFile({ command: 'serve', mode: 'development' }, join(root, 'vite.config.ts'));
  const proxy = loaded?.config.server?.proxy;
  if (proxy === undefined) throw new Error('vite.config.ts has no server.proxy');
  server = await createServer({
    root,
    configFile: false,
    logLevel: 'silent',
    server: { host: '127.0.0.1', port: 0, strictPort: false, proxy },
    optimizeDeps: { noDiscovery: true, include: [] },
  });
  await server.listen();
});

afterAll(async () => {
  vi.unstubAllEnvs();
  await server?.close();
  edge?.closeAllConnections();
  edge?.close();
});

it('the dev server hands the realtime socket to the edge', async () => {
  const { port } = (server.httpServer as Server).address() as AddressInfo;
  const socket = new WebSocket(realtimeUrl(`http://127.0.0.1:${port}`, 'dev'), [REALTIME_PROTOCOL]);
  try {
    const outcome = await new Promise<string>((resolve) => {
      socket.onopen = () => resolve('open');
      socket.onerror = () => resolve('refused');
      setTimeout(() => resolve('unanswered'), 2_000);
    });
    expect(outcome).toBe('open');
    expect(upgrades.map((request) => request.url)).toEqual(['/dev/ws/realtime']);
  } finally {
    socket.close();
  }
});
