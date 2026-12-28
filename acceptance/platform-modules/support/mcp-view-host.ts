/**
 * The test host of spec p8/08 R23: a Playwright page that plays the MCP Apps host (SEP-1865,
 * 2026-01-26) for kn-mcp's view app. Not a test file.
 *
 * - The View is the document kn-mcp answers for `resources/read` of `ui://kn-mcp/view`, read with
 *   the test caller's token; never the built file on disk.
 * - It is drawn in a sandboxed iframe with the `sandbox` and `allow` attributes and the CSP that
 *   spec §10's R6a record lists for the host that passed (Claude Desktop), the CSP set as a
 *   `<meta>` policy; or, for R23's second case, under the extension's default CSP.
 * - The host answers `ui/initialize` with a host context, sends the `show_view` result as
 *   `ui/notifications/tool-result` once the View says `ui/notifications/initialized`, and proxies
 *   the View's `tools/call` to kn-mcp with the test caller's token. A call to a tool whose
 *   `_meta.ui.visibility` lacks `"app"`, or to a tool `tools/list` does not list, is refused and
 *   never reaches kn-mcp.
 *
 * The token stays in the test process: the page only posts messages, and the proxy is an exposed
 * function. The host page and the View are served by `page.route` from one made-up origin, which
 * stands in for the host's sandbox origin (R6a record, departure 4).
 */
import { expect, type APIRequestContext, type Frame, type FrameLocator, type Page } from '@playwright/test';

import { isRecord, type Client } from './api';
import { rpc, resultOf, send, toolsOf, type ToolResult } from './mcp';

export const VIEW_URI = 'ui://kn-mcp/view';
export const VIEW_MIME = 'text/html;profile=mcp-app';
export const APPS_PROTOCOL = '2026-01-26';

/** The test page's origin: the host page at `/`, the View at `/view`. */
export const HOST_ORIGIN = 'https://mcp-view-host.test';
const VIEW_URL = `${HOST_ORIGIN}/view`;

/** How a host draws a View: the iframe's attributes and the document's CSP. */
export interface HostPolicy {
  readonly label: string;
  readonly sandbox: string;
  readonly allow: string;
  readonly csp: string;
}

/**
 * R6a's Claude Desktop record (spec §10), with the sandbox subdomain replaced by the test page's own
 * origin. `frame-ancestors` is left out: a `<meta>` policy cannot carry it (CSP 3 §6.1), and the
 * test page is the only ancestor.
 */
export const RECORDED_POLICY: HostPolicy = {
  label: 'Claude Desktop (R6a record)',
  sandbox: 'allow-scripts allow-same-origin',
  // The record: the permissions policy allows no camera, microphone, geolocation, clipboard or payment.
  allow: "camera 'none'; microphone 'none'; geolocation 'none'; clipboard-read 'none'; clipboard-write 'none'; payment 'none'",
  csp: [
    "default-src 'self'",
    "script-src 'self' 'unsafe-inline' 'unsafe-eval' blob: data: https://assets.claude.ai",
    "style-src 'self' 'unsafe-inline' https://assets.claude.ai",
    "img-src 'self' data: blob: https://assets.claude.ai",
    `connect-src 'self' ${HOST_ORIGIN} blob: data:`,
    "font-src 'self' data: https://assets.claude.ai",
    "media-src 'self' blob: data: https://assets.claude.ai",
    "worker-src 'self' blob: https://assets.claude.ai",
    'frame-src blob: data:',
    "base-uri 'self'",
    "object-src 'none'",
    "form-action 'self'",
    "webrtc 'block'",
    'upgrade-insecure-requests',
    'block-all-mixed-content',
  ].join('; '),
};

/** The extension's default CSP for a View that declares no domains (R6a's browser baseline). */
export const DEFAULT_CSP =
  "default-src 'none'; script-src 'self' 'unsafe-inline'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; media-src 'self' data:; connect-src 'none'";

/** R6a's browser baseline, first row: the default CSP in a sandbox that runs scripts. */
export const DEFAULT_POLICY: HostPolicy = { label: 'the extension default', sandbox: 'allow-scripts allow-same-origin', allow: '', csp: DEFAULT_CSP };

/** R6a's browser baseline, second row: the default plus `'wasm-unsafe-eval'`. */
export const DEFAULT_WASM_POLICY: HostPolicy = {
  ...DEFAULT_POLICY,
  label: "the extension default plus 'wasm-unsafe-eval'",
  csp: DEFAULT_CSP.replace("script-src 'self' 'unsafe-inline'", "script-src 'self' 'unsafe-inline' 'wasm-unsafe-eval'"),
};

/** One JSON-RPC message the View sent, as the host saw it. */
export interface Seen {
  readonly method?: string;
  readonly id?: unknown;
  readonly params?: unknown;
}

/** A CSP violation inside the View, from its own `securitypolicyviolation` events. */
export interface Violation {
  readonly directive: string;
  readonly blocked: string;
}

export interface HostedView {
  readonly page: Page;
  /** The View's frame, for locators. */
  readonly view: FrameLocator;
  /** Every message the View sent, in order. */
  readonly seen: Seen[];
  /** The tool names the host proxied to kn-mcp, in order. */
  readonly proxied: string[];
  /** The arguments of each proxied call, beside `proxied`. */
  readonly calls: { readonly name: string; readonly args: unknown }[];
  /** The path of every platform read the View got: each `view_request`'s, and each answer's in a `view_open`. */
  readonly reads: string[];
  /** The tool names the host refused, in order. */
  readonly refused: string[];
  /** Errors the proxy hit (a kn-mcp answer it could not read); a case expects none. */
  readonly failures: string[];
  /** Sends `method` from inside the View to the host, as the View's own code would; resolves the answer. */
  viewRequest(method: string, params: Record<string, unknown>): Promise<Record<string, unknown>>;
  /** The CSP violations the View has seen so far. */
  violations(): Promise<Violation[]>;
}

export interface HostOptions {
  /** The tool result sent as `ui/notifications/tool-result`: `show_view`'s, or any other for R8's error state. */
  readonly result: ToolResult;
  readonly policy?: HostPolicy;
  /** The host context `ui/initialize` answers. */
  readonly hostContext?: Record<string, unknown>;
  /**
   * The host's own idea of a tool's visibility, by name, over what `tools/list` says. kn-mcp lists
   * no tool without `app` (spec R1, R13), so the refusal case names one here.
   */
  readonly visibility?: Readonly<Record<string, readonly string[]>>;
  /** Changes the View document before it is served (the loadUiCore failure case). */
  readonly transform?: (html: string) => string;
  /**
   * Kn-dev spec p8/21 R1: answer every `ui/notifications/size-changed` with
   * `ui/notifications/host-context-changed` carrying `containerDimensions` (the frame's width and
   * the new height), as a host that reports its container on each resize does.
   */
  readonly echoSizeChanges?: boolean;
}

/** The test page's iframe width (`hostPage`'s style). */
const FRAME_WIDTH = 900;

/** The View document kn-mcp serves for `ui://kn-mcp/view`. */
export async function viewDocument(request: APIRequestContext, client: Client): Promise<string> {
  const result = resultOf(await rpc(request, client, 'resources/read', { uri: VIEW_URI }));
  const contents = Array.isArray(result.contents) ? result.contents.filter(isRecord) : [];
  expect(contents.length, JSON.stringify(result).slice(0, 500)).toBe(1);
  expect(contents[0].mimeType).toBe(VIEW_MIME);
  expect(typeof contents[0].text).toBe('string');
  return contents[0].text as string;
}

/** The tool result of `tools/call` `name`, as a host would forward it. */
export function toolResultMessage(result: ToolResult): Record<string, unknown> {
  return { content: result.content, structuredContent: result.structuredContent, isError: result.isError };
}

/** MCP Apps → visibility: a tool without `_meta.ui.visibility` is `["model", "app"]`. */
export function visibilityOf(tool: { _meta?: unknown } | undefined): readonly string[] {
  if (tool === undefined) return [];
  const meta = isRecord(tool._meta) ? tool._meta : {};
  const ui = isRecord(meta.ui) ? meta.ui : {};
  return Array.isArray(ui.visibility) ? ui.visibility.map(String) : ['model', 'app'];
}

/**
 * The View's WASM replaced by bytes that cannot load: since kn-dev spec p8/15 the element holds
 * the core deflated, and these bytes do not inflate, so the View gets no module and `loadUiCore`
 * fails, as on a host without `DecompressionStream`.
 */
export function breakWasm(html: string): string {
  const pattern = /(<script type="application\/octet-stream" id="kn-ui-core-wasm">)[\s\S]*?(<\/script>)/;
  expect(pattern.test(html), 'the View carries #kn-ui-core-wasm').toBe(true);
  // "\0asm" with no version, not deflated: a module's magic and nothing else.
  return html.replace(pattern, (_, open: string, close: string) => `${open}AGFzbQ==${close}`);
}

function escapeAttribute(value: string): string {
  return value.replace(/&/g, '&amp;').replace(/"/g, '&quot;').replace(/</g, '&lt;');
}

/** The View document under `policy`: the `<meta>` CSP first in `<head>`, then the violation observer. */
function underPolicy(html: string, policy: HostPolicy): string {
  const head = /<head[^>]*>/i;
  expect(head.test(html), 'the View has a <head>').toBe(true);
  // The observer is inline script, which both policies allow; it only records.
  const observer =
    '<script>window.__knViolations=[];addEventListener("securitypolicyviolation",function(e){' +
    'window.__knViolations.push({directive:e.effectiveDirective,blocked:String(e.blockedURI)})});</script>';
  const meta = `<meta http-equiv="Content-Security-Policy" content="${escapeAttribute(policy.csp)}">`;
  return html.replace(head, (tag) => `${tag}${meta}${observer}`);
}

function hostPage(policy: HostPolicy): string {
  return `<!doctype html>
<html lang="en"><head><meta charset="utf-8"><title>kn-acceptance MCP Apps test host</title>
<style>body{margin:0;font:13px system-ui,sans-serif}iframe{display:block;width:${FRAME_WIDTH}px;height:600px;border:0}</style>
</head><body>
<iframe id="view" title="Kelta view" sandbox="${escapeAttribute(policy.sandbox)}" allow="${escapeAttribute(policy.allow)}"></iframe>
<script>
  const frame = document.getElementById('view');
  window.addEventListener('message', async (event) => {
    if (event.source !== frame.contentWindow) return;
    const message = event.data;
    if (message && message.method === 'ui/notifications/size-changed' && message.params) {
      frame.style.height = Math.min(Math.max(Number(message.params.height) || 0, 100), 4000) + 'px';
    }
    const replies = await window.knHost(message);
    for (const reply of replies) frame.contentWindow.postMessage(reply, '*');
  });
  frame.src = '/view';
</script>
</body></html>`;
}

/** Opens the View in `page` as the R23 host, for `client`, and waits until its frame has loaded. */
export async function openView(page: Page, request: APIRequestContext, client: Client, options: HostOptions): Promise<HostedView> {
  const policy = options.policy ?? RECORDED_POLICY;
  const html = underPolicy((options.transform ?? ((text) => text))(await viewDocument(request, client)), policy);
  const tools = await toolsOf(request, client);
  const hostContext = options.hostContext ?? {
    theme: 'light',
    locale: 'en-US',
    timeZone: 'UTC',
    displayMode: 'inline',
    availableDisplayModes: ['inline'],
    containerDimensions: { maxHeight: 4000 },
    platform: 'web',
  };
  const seen: Seen[] = [];
  const proxied: string[] = [];
  const calls: { name: string; args: unknown }[] = [];
  const reads: string[] = [];
  const refused: string[] = [];
  const failures: string[] = [];

  const appMay = (name: string): boolean => {
    const listed = tools.find((tool) => tool.name === name) as ({ _meta?: unknown } & { name: string }) | undefined;
    if (listed === undefined) return false;
    return (options.visibility?.[name] ?? visibilityOf(listed)).includes('app');
  };

  const answer = async (message: unknown): Promise<unknown[]> => {
    if (!isRecord(message) || message.jsonrpc !== '2.0') return [];
    const method = typeof message.method === 'string' ? message.method : undefined;
    seen.push({ method, id: message.id, params: message.params });
    if (method === undefined) return []; // An answer to a host request; the host sends none.
    const reply = (body: Record<string, unknown>) => [{ jsonrpc: '2.0', id: message.id, ...body }];
    if (message.id === undefined) {
      if (method === 'ui/notifications/initialized') {
        return [{ jsonrpc: '2.0', method: 'ui/notifications/tool-result', params: toolResultMessage(options.result) }];
      }
      if (method === 'ui/notifications/size-changed' && options.echoSizeChanges === true) {
        const height = isRecord(message.params) ? Number(message.params.height) || 0 : 0;
        return [
          {
            jsonrpc: '2.0',
            method: 'ui/notifications/host-context-changed',
            params: { containerDimensions: { width: FRAME_WIDTH, height } },
          },
        ];
      }
      return [];
    }
    switch (method) {
      case 'ui/initialize':
        return reply({
          result: {
            protocolVersion: APPS_PROTOCOL,
            hostInfo: { name: 'kn-acceptance test host', version: '1.0.0' },
            hostCapabilities: { openLinks: {}, serverTools: {} },
            hostContext,
          },
        });
      case 'ui/open-link':
        return reply({ result: {} });
      case 'tools/call': {
        const params = isRecord(message.params) ? message.params : {};
        const name = typeof params.name === 'string' ? params.name : '';
        if (!appMay(name)) {
          refused.push(name);
          return reply({ error: { code: -32601, message: `tool ${name} is not visible to apps` } });
        }
        proxied.push(name);
        calls.push({ name, args: params.arguments });
        if (name === 'view_request' && isRecord(params.arguments)) reads.push(String(params.arguments.path));
        try {
          const sent = await send(request, client, JSON.stringify({ jsonrpc: '2.0', id: 1, method: 'tools/call', params }));
          if (sent.status !== 200 || sent.message === null) {
            failures.push(`tools/call ${name}: ${sent.status} ${sent.text.slice(0, 300)}`);
            return reply({ error: { code: -32603, message: `kn-mcp answered ${sent.status}` } });
          }
          const { result, error } = sent.message;
          if (name === 'view_open') reads.push(...answeredPaths(result));
          return reply(error === undefined ? { result } : { error });
        } catch (error) {
          failures.push(`tools/call ${name}: ${String(error)}`);
          return reply({ error: { code: -32603, message: 'the host could not reach kn-mcp' } });
        }
      }
      default:
        return reply({ error: { code: -32601, message: `the host does not answer ${method}` } });
    }
  };

  await page.exposeFunction('knHost', answer);
  await page.route(`${HOST_ORIGIN}/**`, async (route) => {
    const url = new URL(route.request().url());
    if (url.pathname === '/') {
      await route.fulfill({ status: 200, contentType: 'text/html; charset=utf-8', body: hostPage(policy) });
    } else if (url.pathname === '/view') {
      await route.fulfill({ status: 200, contentType: 'text/html; charset=utf-8', body: html });
    } else if (url.pathname === '/favicon.ico') {
      await route.fulfill({ status: 404, body: '' });
    } else {
      // The View fetches nothing (R7): anything else it asks for is a failure, answered 404.
      failures.push(`the View asked for ${url.pathname}`);
      await route.fulfill({ status: 404, body: '' });
    }
  });
  await page.goto(`${HOST_ORIGIN}/`);
  const frame = await viewFrame(page);
  await frame.waitForLoadState('load');

  let next = 1;
  return {
    page,
    view: page.frameLocator('#view'),
    seen,
    proxied,
    calls,
    reads,
    refused,
    failures,
    viewRequest: (method, params) =>
      frame.evaluate(
        ({ id, method: name, params: body }) =>
          new Promise<Record<string, unknown>>((resolve) => {
            const heard = (event: MessageEvent) => {
              const data = event.data as Record<string, unknown> | null;
              if (event.source !== window.parent || data === null || typeof data !== 'object' || data.id !== id) return;
              window.removeEventListener('message', heard);
              resolve(data);
            };
            window.addEventListener('message', heard);
            window.parent.postMessage({ jsonrpc: '2.0', id, method: name, params: body }, '*');
          }),
        // A string id never meets the View's own numeric ids.
        { id: `acceptance-${next++}`, method, params },
      ),
    violations: () => frame.evaluate(() => ((window as unknown as { __knViolations?: Violation[] }).__knViolations ?? []).slice()),
  };
}

async function viewFrame(page: Page): Promise<Frame> {
  const deadline = Date.now() + 30_000;
  for (;;) {
    const frame = page.frames().find((candidate) => candidate.url() === VIEW_URL);
    if (frame !== undefined) return frame;
    if (Date.now() > deadline) throw new Error(`the View's frame (${VIEW_URL}) did not load`);
    await new Promise((resolve) => setTimeout(resolve, 100));
  }
}

/** The paths a `view_open` result answers. */
function answeredPaths(result: unknown): string[] {
  const content = isRecord(result) && isRecord(result.structuredContent) ? result.structuredContent : {};
  return Array.isArray(content.answers) ? content.answers.filter(isRecord).map((answer) => String(answer.path)) : [];
}
