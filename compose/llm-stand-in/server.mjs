// Test-only HTTPS LLM provider. Script each tag using the separate loopback-published admin port.
import { readFileSync } from 'node:fs';
import { createServer as createHttp } from 'node:http';
import { createServer as createHttps } from 'node:https';
import { setTimeout as delay } from 'node:timers/promises';
import { pathToFileURL } from 'node:url';

const validTag = /^[a-zA-Z0-9_-]{1,96}$/;

function reply(response, status, body) {
  response.writeHead(status, { 'content-type': 'application/json' });
  response.end(JSON.stringify(body));
}

async function json(request) {
  const buffers = [];
  let bytes = 0;
  for await (const chunk of request) {
    bytes += chunk.length;
    if (bytes > 4 * 1024 * 1024) throw new Error('request too large');
    buffers.push(chunk);
  }
  return JSON.parse(Buffer.concat(buffers).toString('utf8'));
}

function handler(action) {
  return (request, response) => {
    action(request, response).catch(() => reply(response, 400, { error: 'invalid request' }));
  };
}

export function createStandIn() {
  const scripts = new Map();
  const admin = createHttp(handler(async (request, response) => {
    const path = new URL(request.url, 'http://localhost').pathname;
    if (request.method === 'GET' && path === '/_admin/health') return reply(response, 200, { ok: true });
    const tag = path.match(/^\/_admin\/cases\/([a-zA-Z0-9_-]{1,96})$/)?.[1];
    if (!tag) return reply(response, 404, { error: 'unknown route' });
    if (request.method === 'PUT') {
      const controls = await json(request);
      if (!controls || typeof controls !== 'object' || Array.isArray(controls)) {
        return reply(response, 400, { error: 'expected an object' });
      }
      const { status = 200, delayMs = 0, failTimes = 0, usage = { input: 3, output: 2 } } = controls;
      if (!Number.isInteger(status) || status < 200 || status > 599 ||
        !Number.isInteger(delayMs) || delayMs < 0 || delayMs > 60_000 ||
        !Number.isInteger(failTimes) || failTimes < 0 ||
        !Number.isSafeInteger(usage?.input) || usage.input < 0 ||
        !Number.isSafeInteger(usage?.output) || usage.output < 0 ||
        (controls.outputs !== undefined && (!Array.isArray(controls.outputs) || controls.outputs.length === 0)) ||
        (controls.aside !== undefined && (typeof controls.aside?.system !== 'string' || controls.aside.system === ''))) {
        return reply(response, 400, { error: 'invalid case controls' });
      }
      scripts.set(tag, { ...controls, status, delayMs, failTimes, usage, requests: [], asides: [] });
      return reply(response, 200, { ok: true });
    }
    if (request.method === 'DELETE') {
      scripts.delete(tag);
      return reply(response, 200, { ok: true });
    }
    const script = scripts.get(tag);
    if (request.method === 'GET' && script) return reply(response, 200, { requests: script.requests, asides: script.asides });
    return reply(response, 404, { error: 'unknown case' });
  }));

  const cert = (file) => readFileSync(new URL(`./certs/${file}.test-only.pem`, import.meta.url));
  const provider = createHttps({ key: cert('llm-stand-in-key'), cert: cert('llm-stand-in') },
    handler(async (request, response) => {
      const url = new URL(request.url, 'https://llm.stand-in.test');
      const messages = url.pathname === '/v1/messages';
      if (request.method !== 'POST' || (!messages && url.pathname !== '/v1/chat/completions')) {
        return reply(response, 404, { error: 'unknown route' });
      }
      const body = await json(request);
      const marker = JSON.stringify([body.messages, body.system]).match(/\[acc:([a-zA-Z0-9_-]{1,96})\]/)?.[1];
      const tag = request.headers['x-acc-tag'] ?? marker;
      const script = typeof tag === 'string' && validTag.test(tag) ? scripts.get(tag) : undefined;
      if (!script) return reply(response, 404, { error: 'unknown case' });
      const kept = { path: url.pathname, query: url.search, headers: request.headers, body };
      // `aside {system, output}` answers a call whose system prompt holds `system`, whenever it comes, and
      // counts it apart: a preparing call that only some workspaces need leaves the rest as scripted.
      const aside = script.aside && JSON.stringify([body.messages, body.system]).includes(JSON.stringify(script.aside.system).slice(1, -1));
      (aside ? script.asides : script.requests).push(kept);
      const attempt = script.requests.length;
      if (!aside && script.delayMs > 0) await delay(script.delayMs);
      if (!aside && (attempt <= script.failTimes || (script.failTimes === 0 && script.status >= 300))) {
        return reply(response, script.status >= 300 ? script.status : 503, { error: 'scripted provider failure' });
      }
      // `outputs` answers the first call that succeeds with its first entry, and so on; the last one stays.
      const at = Math.min(attempt - script.failTimes, script.outputs?.length ?? 0) - 1;
      const text = JSON.stringify(script.echoAuthorization
        ? { answer: request.headers.authorization ?? '' }
        : aside ? script.aside.output : (script.outputs?.[at] ?? script.output ?? { answer: 'stand-in' }));
      const { input, output } = script.usage;
      const status = script.status < 300 ? script.status : 200;
      return messages
        ? reply(response, status, {
            content: [{ type: 'text', text }], stop_reason: script.finishReason ?? 'end_turn',
            usage: { input_tokens: input, output_tokens: output },
          })
        : reply(response, status, {
            choices: [{ message: { content: text }, finish_reason: script.finishReason ?? 'stop' }],
            usage: { prompt_tokens: input, completion_tokens: output },
          });
    }));

  return { admin, provider };
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const { admin, provider } = createStandIn();
  admin.listen(Number(process.env.LLM_ADMIN_PORT ?? 8080), '0.0.0.0');
  provider.listen(Number(process.env.LLM_PROVIDER_PORT ?? 443), '0.0.0.0');
}
