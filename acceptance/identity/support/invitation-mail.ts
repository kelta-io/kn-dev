/** Mailpit-only test driver. Node fetch keeps emailed credentials outside Playwright network
 * traces. Never attach these message bodies or links to reports or error messages. */
import assert from 'node:assert/strict';
import { registerRunSecret } from './run-secrets';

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
export async function nextInvitationLink(email: string, previous: readonly string[], issuer: string, previousLinks: readonly string[] = []): Promise<string> {
  const deadline = Date.now() + 60_000;
  const matches = new Set<string>();
  const excludedLinks = new Set(previousLinks);
  const seen = new Set(previous);
  while (Date.now() < deadline) {
    for (const id of await invitationMailIds(email)) {
      if (seen.has(id)) continue;
      const message = await json(`/api/v1/message/${encodeURIComponent(id)}`);
      seen.add(id);
      const recipients = Array.isArray(message.To) ? message.To.filter(object) : [];
      assert.equal(recipients.length, 1, 'identity notification has one recipient');
      assert.ok(recipients[0].Address === email, 'notification goes to the stored target email');
      const body = `${String(message.Text ?? '')}\n${String(message.HTML ?? '')}`;
      const candidates = [...body.matchAll(/https?:\/\/[^\s<>"']+/g)].map(match => match[0]);
      const links = candidates.filter(candidate => {
        try {
          const url = new URL(candidate);
          return `${url.origin}${url.pathname}` === `${issuer}/claim` && url.search === '' && /^#[A-Za-z0-9_-]{43}$/.test(url.hash);
        } catch { return false; }
      });
      const unique = [...new Set(links)];
      // Password-changed/lock notices may arrive in the same recipient's mailbox. Only
      // messages with the actual credential link satisfy this delivery assertion.
      if (unique.length === 0) continue;
      assert.equal(unique.length, 1, 'message has one distinct issuer-bound fragment claim link');
      const token = new URL(unique[0]).hash.slice(1);
      registerRunSecret(token);
      assert.ok(!String(message.Subject ?? '').includes(token), 'secret action token must not appear in subject');
      // SMTP delivery is at least once: a retry of an old intent can arrive after
      // resend. Exclude its credential, and deduplicate copies of the new intent.
      if (!excludedLinks.has(unique[0])) matches.add(unique[0]);
    }
    if (matches.size > 0) break;
    await new Promise(resolve => setTimeout(resolve, 250));
  }
  assert.equal(matches.size, 1, 'one distinct new credential link must reach the disposable sink');
  return [...matches][0];
}
/** Waits for a linkless notice among mail not in `previous`. SMTP is at least once, so a copy is
 * fine; the once-per-transition intent is kn-identity's native proof. Answers only its subject. */
export async function nextNotice(email: string, previous: readonly string[], subject: RegExp): Promise<string> {
  const deadline = Date.now() + 60_000;
  const seen = new Set(previous);
  while (Date.now() < deadline) {
    for (const id of await invitationMailIds(email)) {
      if (seen.has(id)) continue;
      const message = await json(`/api/v1/message/${encodeURIComponent(id)}`);
      seen.add(id);
      const found = String(message.Subject ?? '');
      if (!subject.test(found)) continue;
      const body = `${String(message.Text ?? '')}\n${String(message.HTML ?? '')}`;
      assert.ok(!body.includes('/claim'), 'a notice carries no credential link');
      return found;
    }
    await new Promise(resolve => setTimeout(resolve, 250));
  }
  throw new Error('the notice did not arrive within the fixed deadline');
}
