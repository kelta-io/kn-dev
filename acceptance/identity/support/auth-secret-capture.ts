import { credentialDocument, credentialCookies, SESSION_COOKIE } from '../../support/credential-results';
/** Private runner instrumentation only. No Playwright runtime import across suite installs. */
// Structural event surfaces keep each suite independently installable. Even a type-only
// import from another suite would require that suite's node_modules during typechecking.
interface CapturedRequest {
  url(): string;
  headers(): Record<string, string>;
  postData(): string | null;
}
interface CapturedResponse {
  url(): string;
  headersArray(): Promise<Array<{ name: string; value: string }>>;
  body(): Promise<Buffer>;
}
interface CapturedContext {
  on(event: 'request', listener: (request: CapturedRequest) => void): unknown;
  on(event: 'response', listener: (response: CapturedResponse) => void): unknown;
  off(event: 'request', listener: (request: CapturedRequest) => void): unknown;
  off(event: 'response', listener: (response: CapturedResponse) => void): unknown;
  cookies(): Promise<Array<{ name: string; value: string }>>;
  close(): Promise<void>;
}
import { beginRunSecretCapture, markRunSecretCaptureIncomplete, registerRunSecret } from '../../support/run-secrets.mjs';

const BODY_LIMIT = 64 * 1024, PENDING_LIMIT = 64, VALUE_LIMIT = 4096;
const fields = new Set(['code', 'code_verifier', 'refresh_token', 'client_secret', 'access_token', 'id_token', 'id_token_hint', 'password', 'currentPassword', 'newPassword', 'confirmPassword', 'token']);
const responseFields = new Set(['access_token', 'id_token', 'refresh_token', 'client_secret']);
const endpoint = /\/(?:oauth2\/)?(?:tokens?|direct-login|login|claim(?:-links)?|authorize|oidc-clients)(?:\/|$)|\/auth\//;
function bounded(value: string): void { if (Buffer.byteLength(value) > BODY_LIMIT) throw new Error('capture limit'); }

/** Why a capture failed closed: a fixed word, never a value, so a report can say it safely. */
export type CaptureFailure = string;
export interface AuthSecretCapture { finish(): Promise<void>; reasons(): CaptureFailure[] }
const incomplete = (reasons: CaptureFailure[]): Error =>
  Object.assign(new Error('authentication secret capture incomplete'), { reasons: [...reasons] });
/** Exported parser seams are exercised with portable canaries; they never print input. */
export function authValues(value: unknown, save: (value: string) => void, depth = 0, count = { n: 0 }, allowed = fields): void {
  if (++count.n > 2048 || depth > 8) throw new Error('capture limit');
  if (value === null || typeof value !== 'object') return;
  for (const [key, child] of Object.entries(value)) {
    if (allowed.has(key) && typeof child === 'string' && child) { bounded(child); save(child); }
    else if (child !== null && typeof child === 'object') authValues(child, save, depth + 1, count, allowed);
  }
}
export function captureForm(body: string, save: (value: string) => void): void {
  bounded(body);
  const form = new URLSearchParams(body);
  let count = 0;
  for (const [key, value] of form) {
    if (++count > 2048) throw new Error('capture limit');
    if (fields.has(key) && value) save(value);
  }
}
export function captureCookies(header: string, save: (value: string) => void): void {
  bounded(header);
  credentialCookies(header, save);
}

export function captureAuthSecrets(context: CapturedContext): AuthSecretCapture {
  if (!process.env.KN_GATE_SECRETS) return { finish: async () => {}, reasons: () => [] };
  const complete = beginRunSecretCapture();
  const pending = new Set<Promise<void>>(), seen = new Set<string>();
  let failed = false, finished = false;
  const why = new Set<CaptureFailure>();
  const fail = (reason: string): void => { failed = true; why.add(reason); markRunSecretCaptureIncomplete(); };
  const save = (value: string): void => {
    bounded(value);
    if (seen.has(value)) return;
    if (seen.size >= VALUE_LIMIT) throw new Error('capture limit');
    seen.add(value);
    registerRunSecret(value);
    // Retained wire traces may contain encoded form/query values rather than decoded tokens.
    for (const encoded of [encodeURIComponent(value), new URLSearchParams({ s: value }).toString().slice(2)]) {
      if (encoded !== value) registerRunSecret(encoded);
    }
  };
  const schedule = (work: () => Promise<void>): void => {
    if (pending.size >= PENDING_LIMIT) { fail('pending-limit'); return; }
    const task = Promise.resolve().then(work).catch((error: unknown) => {
      fail(error instanceof Error && error.message === 'capture limit' ? 'response-limit' : 'response-body');
    });
    pending.add(task);
    void task.then(() => pending.delete(task));
  };
  const request = (req: CapturedRequest): void => {
    try {
      const rawUrl = req.url(); bounded(rawUrl);
      const url = new URL(rawUrl);
      if (!endpoint.test(url.pathname)) return;
      captureForm(url.search.slice(1), save);
      const headers = req.headers();
      const authorization = headers.authorization ?? '';
      bounded(authorization);
      if (/^Bearer /i.test(authorization)) save(authorization.slice(7));
      if (/^Basic /i.test(authorization)) {
        save(authorization.slice(6));
        const pair = Buffer.from(authorization.slice(6), 'base64').toString('utf8');
        const colon = pair.indexOf(':');
        if (colon >= 0 && pair.slice(colon + 1)) save(pair.slice(colon + 1));
      }
      captureCookies(headers.cookie ?? '', save);
      const body = req.postData();
      if (body) {
        bounded(body);
        if ((headers['content-type'] ?? '').includes('application/json')) authValues(JSON.parse(body), save);
        else if ((headers['content-type'] ?? '').includes('application/x-www-form-urlencoded')) captureForm(body, save);
      }
    } catch { fail('request'); }
  };
  const response = (res: CapturedResponse): void => {
    let kind = '';
    try { kind = endpoint.exec(new URL(res.url()).pathname)?.[0]?.replace(/\//g, '') || ''; } catch { fail('response-headers'); return; }
    if (!kind) return;
    schedule(async () => {
      // The body is requested before anything is awaited: the browser drops a response's buffer
      // once the page navigates, and the headers' round trip is long enough to lose it. A body
      // nothing needs (not JSON, a redirect) is ignored, whatever its request did.
      const requested = res.body().then((value) => ({ value }), (error: unknown) => ({ error }));
      const headers = await res.headersArray();
      if (headers.length > 256 || headers.reduce((n, h) => n + Buffer.byteLength(h.name) + Buffer.byteLength(h.value), 0) > BODY_LIMIT) throw new Error('capture limit');
      for (const { name, value } of headers) {
        if (name.toLowerCase() === 'set-cookie') captureCookies(value, save);
        if (name.toLowerCase() === 'location') {
          const url = new URL(value, res.url());
          captureForm(url.search.slice(1), save);
        }
      }
      const contentType = headers.find(h => h.name.toLowerCase() === 'content-type')?.value ?? '';
      if (!contentType.includes('json')) return;
      const declared = headers.find(h => h.name.toLowerCase() === 'content-length')?.value;
      if (declared !== undefined && (!/^\d+$/.test(declared) || Number(declared) > BODY_LIMIT)) throw new Error('capture limit');
      // Playwright owns network buffering and exposes no portable streaming body API. Bound
      // our decode/parse independently, including chunked responses without Content-Length.
      const answer = await requested;
      if ('error' in answer) {
        // Fixed words only: which endpoint family, and what kind of read error, never a value.
        const text = answer.error instanceof Error ? answer.error.message : '';
        const how = /No resource with given identifier|No data found/i.test(text) ? 'evicted' : /closed/i.test(text) ? 'closed' : /redirect/i.test(text) ? 'redirect' : 'other';
        fail(`response-body[${kind}:${how}]`);
        return;
      }
      const body = answer.value;
      if (body.length > BODY_LIMIT) throw new Error('capture limit');
      const document: unknown = JSON.parse(body.toString('utf8'));
      authValues(document, save, 0, { n: 0 }, responseFields);
      credentialDocument(document, save);
    });
  };
  context.on('request', request);
  context.on('response', response);
  // Seed shared saved-state refresh cookies as well as future rotation responses.
  schedule(async () => { for (const cookie of await context.cookies()) if ((/^(?:__Secure-)?kn_rt$/.test(cookie.name) || SESSION_COOKIE.test(cookie.name)) && cookie.value) save(cookie.value); });
  return { async finish() {
    if (finished) { if (failed) throw incomplete([...why]); return; }
    // One bounded teardown covers drains AND close. A timed-out observer keeps its private
    // pending marker: the runner must reject artifacts even if the process is terminated.
    let timeout: ReturnType<typeof setTimeout> | undefined;
    try {
      await Promise.race([
        (async () => {
          while (pending.size) await Promise.all([...pending]);
          await context.close();
          while (pending.size) await Promise.all([...pending]);
        })(),
        new Promise<void>(resolve => { timeout = setTimeout(() => { fail('teardown-timeout'); resolve(); }, 5000); }),
      ]);
    } catch { fail('teardown'); }
    finally {
      if (timeout) clearTimeout(timeout);
      context.off('request', request); context.off('response', response);
      finished = true;
    }
    if (!failed) complete();
    if (failed) throw incomplete([...why]);
  }, reasons: () => [...why] };
}
