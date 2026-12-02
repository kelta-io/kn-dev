#!/usr/bin/env node
/**
 * The R6a host-policy spike (kn-dev spec p8/08 R6a): a zero-dependency MCP server with two MCP Apps
 * Views that report what the host applies to them. It is test tooling, not kn-mcp: it holds no
 * tenant data, reads nothing from Kelta and needs no sign-in.
 *
 *   node spikes/m-mcp-app-host-policy/server.mjs                 # stdio (Claude Desktop, a local server)
 *   node spikes/m-mcp-app-host-policy/server.mjs --http 8787     # Streamable HTTP on 127.0.0.1:8787/mcp
 *
 * Tools: `spike_small` (a View that compiles a 1 KiB WASM module), `spike_core` (the same View with
 * `kn-ui-core`'s committed WASM inline as base64, the size the real view app will have), and the
 * app-only `spike_report`, which the Views call with their findings. Each report is written to
 * `--out` (default `spikes/m-mcp-app-host-policy/reports/`, git-ignored) and to stderr.
 */
import { createHash } from 'node:crypto';
import { mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { createServer } from 'node:http';
import { dirname, join, resolve } from 'node:path';
import { createInterface } from 'node:readline';
import { fileURLToPath } from 'node:url';
import { brotliCompressSync, constants as zlib } from 'node:zlib';

const here = dirname(fileURLToPath(import.meta.url));
const root = resolve(here, '../..');
const wasmDir = join(root, 'kn-sdk-web/packages/ui-core/wasm');

const args = process.argv.slice(2);
const flag = (name) => {
  const i = args.indexOf(name);
  return i === -1 ? undefined : args[i + 1];
};
const httpPort = flag('--http');
const outDir = resolve(flag('--out') ?? join(here, 'reports'));

const log = (...parts) => process.stderr.write(`[mcp-app-spike] ${parts.join(' ')}\n`);

/** A valid 1024-byte module: `add(i32, i32) -> i32`, padded with a custom section. */
export function smallWasm() {
  const head = [
    0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x00,
    0x01, 0x07, 0x01, 0x60, 0x02, 0x7f, 0x7f, 0x01, 0x7f,
    0x03, 0x02, 0x01, 0x00,
    0x07, 0x07, 0x01, 0x03, 0x61, 0x64, 0x64, 0x00, 0x00,
    0x0a, 0x09, 0x01, 0x07, 0x00, 0x20, 0x00, 0x20, 0x01, 0x6a, 0x0b,
  ];
  const contentLength = 1024 - head.length - 3; // id byte + two LEB bytes
  const content = [0x03, 0x70, 0x61, 0x64, ...new Array(contentLength - 4).fill(0x2e)];
  const bytes = Uint8Array.from([...head, 0x00, (contentLength & 0x7f) | 0x80, contentLength >> 7, ...content]);
  if (bytes.length !== 1024) throw new Error(`small wasm is ${bytes.length} bytes`);
  return bytes;
}

/** The wasm-bindgen glue as a classic-free inline module that exposes its exports on `window`. */
function inlineGlue() {
  const glue = readFileSync(join(wasmDir, 'kn_ui_core_wasm.js'), 'utf8');
  const out = glue
    .replace(/^export class UiCore/m, 'class UiCore')
    .replace(/^export \{ initSync, __wbg_init as default \};$/m, 'window.__knGlue = { initSync, init: __wbg_init, UiCore };');
  if (out.includes('\nexport ')) throw new Error('the glue has an export the spike does not rewrite');
  return out.replaceAll('</script', '<\\/script');
}

function viewHtml(variant) {
  const template = readFileSync(join(here, 'probe.html'), 'utf8');
  const small = Buffer.from(smallWasm()).toString('base64');
  const core = variant === 'core' ? readFileSync(join(wasmDir, 'kn_ui_core_wasm_bg.wasm')).toString('base64') : '';
  return template
    .replaceAll('__VARIANT__', () => variant)
    .replace('__SMALL_WASM__', () => small)
    .replace('__CORE_WASM__', () => core)
    .replace('/*__GLUE__*/', () => (variant === 'core' ? inlineGlue() : 'window.__knGlue = null;'));
}

const views = {
  small: viewHtml('small'),
  core: viewHtml('core'),
};
for (const [name, html] of Object.entries(views)) {
  const raw = Buffer.byteLength(html);
  const br = brotliCompressSync(html, { params: { [zlib.BROTLI_PARAM_QUALITY]: 11 } }).length;
  const sha = createHash('sha256').update(html).digest('hex').slice(0, 16);
  log(`view ${name}: ${raw} bytes raw, ${br} brotli, sha256 ${sha}…`);
}

const MIME = 'text/html;profile=mcp-app';
// R6's `_meta.ui`, exactly as the view app will send it.
const UI_META = { csp: { connectDomains: [], resourceDomains: [], frameDomains: [], baseUriDomains: [] }, prefersBorder: true };
const uri = (variant) => `ui://kn-spike/probe-${variant}`;

const TOOLS = [
  {
    name: 'spike_small',
    title: 'MCP Apps probe (1 KiB WASM)',
    description: 'Shows a probe View that reports the MCP Apps host policy (CSP, sandbox, WASM compile, data: fonts). Call it when asked to run the small MCP Apps probe.',
    inputSchema: { type: 'object', properties: {}, additionalProperties: false },
    annotations: { readOnlyHint: true, openWorldHint: false },
    _meta: { ui: { resourceUri: uri('small') } },
  },
  {
    name: 'spike_core',
    title: 'MCP Apps probe (kn-ui-core WASM)',
    description: "Shows a probe View that also compiles Kelta's UI core WASM (about 4 MB inline). Call it when asked to run the core MCP Apps probe.",
    inputSchema: { type: 'object', properties: {}, additionalProperties: false },
    annotations: { readOnlyHint: true, openWorldHint: false },
    _meta: { ui: { resourceUri: uri('core') } },
  },
  {
    name: 'spike_report',
    title: 'Probe report',
    description: 'Used by the probe View only: records its findings.',
    inputSchema: { type: 'object', properties: { report: { type: 'object' } }, required: ['report'], additionalProperties: false },
    annotations: { readOnlyHint: false, openWorldHint: false },
    _meta: { ui: { resourceUri: uri('small'), visibility: ['app'] } },
  },
];

let lastInitialize = null;

function writeReport(report) {
  mkdirSync(outDir, { recursive: true });
  const stamp = new Date().toISOString().replaceAll(':', '-');
  const file = join(outDir, `report-${report?.variant ?? 'unknown'}-${stamp}.json`);
  writeFileSync(file, `${JSON.stringify({ receivedAt: new Date().toISOString(), initialize: lastInitialize, report }, null, 2)}\n`);
  log(`report written: ${file}`);
  log(JSON.stringify(report));
  return file;
}

/** One JSON-RPC message in, one response out (or `undefined` for a notification). */
function handle(message) {
  const { id, method, params } = message;
  const ok = (result) => ({ jsonrpc: '2.0', id, result });
  const fail = (code, msg) => ({ jsonrpc: '2.0', id, error: { code, message: msg } });
  if (id === undefined) {
    log(`notification ${method}`);
    return undefined;
  }
  switch (method) {
    case 'initialize':
      lastInitialize = { protocolVersion: params?.protocolVersion, clientInfo: params?.clientInfo, capabilities: params?.capabilities };
      log(`initialize from ${JSON.stringify(params?.clientInfo)} capabilities ${JSON.stringify(params?.capabilities)}`);
      return ok({
        protocolVersion: params?.protocolVersion ?? '2025-06-18',
        capabilities: { tools: {}, resources: {} },
        serverInfo: { name: 'kn-mcp-app-spike', version: '0.1.0' },
        instructions: 'A probe server for the MCP Apps host policy. Call spike_small or spike_core when asked.',
      });
    case 'ping':
      return ok({});
    case 'tools/list':
      return ok({ tools: TOOLS });
    case 'tools/call': {
      const name = params?.name;
      if (name === 'spike_small' || name === 'spike_core') {
        const variant = name === 'spike_small' ? 'small' : 'core';
        return ok({
          content: [{ type: 'text', text: `Showing the ${variant} MCP Apps probe. Its findings go to the server, not to you; nothing else to do.` }],
          structuredContent: { kind: 'kn-spike', variant },
        });
      }
      if (name === 'spike_report') {
        const file = writeReport(params?.arguments?.report);
        return ok({ content: [{ type: 'text', text: `recorded ${file.split('/').pop()}` }], structuredContent: { recorded: true } });
      }
      return fail(-32602, `unknown tool ${name}`);
    }
    case 'resources/list':
      return ok({ resources: [] });
    case 'resources/templates/list':
      return ok({ resourceTemplates: [] });
    case 'resources/read': {
      const variant = Object.keys(views).find((v) => uri(v) === params?.uri);
      if (variant === undefined) return fail(-32002, `resource not found: ${params?.uri}`);
      log(`resources/read ${params.uri}`);
      return ok({ contents: [{ uri: params.uri, mimeType: MIME, text: views[variant], _meta: { ui: UI_META } }] });
    }
    default:
      return fail(-32601, `method not found: ${method}`);
  }
}

function handleBatch(input) {
  if (Array.isArray(input)) return input.map(handle).filter((r) => r !== undefined);
  return handle(input);
}

if (httpPort === undefined) {
  const rl = createInterface({ input: process.stdin });
  rl.on('line', (line) => {
    if (line.trim() === '') return;
    let reply;
    try {
      reply = handleBatch(JSON.parse(line));
    } catch (error) {
      reply = { jsonrpc: '2.0', id: null, error: { code: -32700, message: String(error) } };
    }
    if (reply !== undefined && !(Array.isArray(reply) && reply.length === 0)) process.stdout.write(`${JSON.stringify(reply)}\n`);
  });
  log('stdio ready');
} else {
  const server = createServer((req, res) => {
    const url = new URL(req.url ?? '/', 'http://localhost');
    if (url.pathname === '/host' && req.method === 'GET') {
      // A local stand-in host (not a real one): checks the probe itself before a real host runs it.
      res.writeHead(200, { 'Content-Type': 'text/html; charset=utf-8' }).end(readFileSync(join(here, 'test-host.html'), 'utf8'));
      return;
    }
    if (url.pathname !== '/mcp') {
      res.writeHead(404).end();
      return;
    }
    if (req.method !== 'POST') {
      res.writeHead(405, { Allow: 'POST' }).end();
      return;
    }
    const chunks = [];
    req.on('data', (c) => chunks.push(c));
    req.on('end', () => {
      let reply;
      try {
        reply = handleBatch(JSON.parse(Buffer.concat(chunks).toString('utf8')));
      } catch (error) {
        reply = { jsonrpc: '2.0', id: null, error: { code: -32700, message: String(error) } };
      }
      if (reply === undefined || (Array.isArray(reply) && reply.length === 0)) {
        res.writeHead(202).end();
        return;
      }
      res.writeHead(200, { 'Content-Type': 'application/json' }).end(JSON.stringify(reply));
    });
  });
  server.listen(Number(httpPort), '127.0.0.1', () => log(`http ready on http://127.0.0.1:${httpPort}/mcp`));
}
