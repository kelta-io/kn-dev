/** Mailpit-only test driver. Node fetch keeps emailed credentials outside Playwright network
 * traces. Never attach these message bodies or links to reports or error messages. */
import assert from 'node:assert/strict';

function endpoint(path: string): string {
  const base = process.env.MAILPIT_URL;
  if (!base) throw new Error('P2/17 requires the disposable MAILPIT_URL fixture');
  return `${base.replace(/\/+$/, '')}${path}`;
}
function object(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}
async function json(path: string): Promise<Record<string, unknown>> {
  const response = await fetch(endpoint(path), { signal: AbortSignal.timeout(10_000) });
  assert.equal(response.status, 200, 'Mailpit fixture read must succeed');
  const body: unknown = await response.json();
  assert.ok(object(body), 'Mailpit response must be an object');
  return body;
}
export async function invitationMailIds(email: string): Promise<string[]> {
  assert.ok(/^[^"\s]+@[^"\s]+$/.test(email), 'generated test recipient is valid');
  const body = await json(`/api/v1/search?query=${encodeURIComponent(`to:"${email}"`)}`);
  assert.ok(Array.isArray(body.messages), 'Mailpit search must return its messages list');
  return body.messages.filter(object).map(message => String(message.ID));
}
export async function nextInvitationLink(email: string, previous: readonly string[], issuer: string): Promise<string> {
  const deadline = Date.now() + 60_000;
  let ids: string[] = [];
  while (Date.now() < deadline) {
    ids = (await invitationMailIds(email)).filter(id => !previous.includes(id));
    if (ids.length) break;
    await new Promise(resolve => setTimeout(resolve, 250));
  }
  assert.equal(ids.length, 1, 'one new invitation must reach the disposable sink');
  const message = await json(`/api/v1/message/${encodeURIComponent(ids[0])}`);
  const recipients = Array.isArray(message.To) ? message.To.filter(object) : [];
  assert.equal(recipients.length, 1, 'invite has one recipient');
  assert.ok(recipients[0].Address === email, 'invite goes to the stored target email');
  const text = String(message.Text ?? '');
  const html = String(message.HTML ?? '');
  const candidates = [...`${text}\n${html}`.matchAll(/https?:\/\/[^\s<>"']+/g)].map(match => match[0]);
  const links = candidates.filter(candidate => {
    try {
      const url = new URL(candidate);
      return `${url.origin}${url.pathname}` === `${issuer}/claim` && url.search === '' && /^#[A-Za-z0-9_-]{43}$/.test(url.hash);
    } catch { return false; }
  });
  const unique = [...new Set(links)];
  assert.equal(unique.length, 1, 'message contains exactly one distinct issuer-bound fragment claim link');
  const token = new URL(unique[0]).hash.slice(1);
  assert.ok(!String(message.Subject ?? '').includes(token), 'secret action token must not appear in subject');
  return unique[0];
}
