// Spec p5/13: the suppression list, the SUPPRESSED status and RFC 8058 one-click unsubscribe.
// Kelta Next only; every case skips until the stack has built p5/13 (support/slices.ts).
import { expect, test } from '@playwright/test';

import { admin, call, need, member, raw, resourcesOf, show, tenantB, type Client } from '../support/api';
import {
  addSuppression,
  clearSuppressions,
  createTemplate,
  deleteTemplate,
  expectNoMail,
  freshRecipient,
  mailIdsTo,
  messageIn,
  MESSAGES,
  ONE_CLICK,
  send,
  suppressionsOf,
  tampered,
  unsubscribeUrl,
  waitForMail,
  waitForSuppression,
} from '../support/mail';
import { forSlice } from '../support/slices';

test.describe('P5.13 suppression and one-click unsubscribe', forSlice('p5/13'), () => {
  let news: { key: string; id: string };
  let receipt: { key: string; id: string };

  test.beforeAll(async ({ request }) => {
    news = await createTemplate(request, admin, false);
    receipt = await createTemplate(request, admin, true);
  });

  test.afterAll(async ({ request }) => {
    if (news !== undefined) await deleteTemplate(request, admin, news.id);
    if (receipt !== undefined) await deleteTemplate(request, admin, receipt.id);
  });

  /** Sends one non-transactional mail to a fresh address and returns its address and one-click URL. */
  async function linkFor(request: Parameters<typeof send>[0]): Promise<{ to: string; url: string; messageId: string }> {
    const to = freshRecipient();
    const sent = await send(request, admin, to, news.key);
    const mail = await waitForMail(request, to);
    return { to, url: unsubscribeUrl(mail), messageId: sent.id };
  }

  test('non-transactional mail carries one-click List-Unsubscribe and List-Unsubscribe-Post', async ({ request }) => {
    const to = freshRecipient();
    await send(request, admin, to, news.key);
    const mail = await waitForMail(request, to);
    const url = new URL(unsubscribeUrl(mail));
    const base = new URL(admin.base);
    expect(url.origin).toBe(base.origin);
    expect(url.pathname).toBe(`${base.pathname.replace(/\/+$/, '')}/notify/unsubscribe`);
    expect([...url.searchParams.keys()]).toEqual(['t']);
    expect(mail.headers['list-unsubscribe'][0]).not.toContain('mailto:');
    const lower = url.toString().toLowerCase();
    expect(lower).not.toContain(to.toLowerCase());
    expect(lower).not.toContain(encodeURIComponent(to).toLowerCase());
    expect(mail.headers['list-unsubscribe-post']).toEqual(['List-Unsubscribe=One-Click']);
  });

  test('transactional mail carries no List-Unsubscribe', async ({ request }) => {
    const to = freshRecipient();
    await send(request, admin, to, receipt.key);
    const mail = await waitForMail(request, to);
    expect(mail.headers['list-unsubscribe']).toBeUndefined();
    expect(mail.headers['list-unsubscribe-post']).toBeUndefined();
  });

  test('the one-click POST suppresses the address as UNSUBSCRIBE', async ({ request }) => {
    const { to, url, messageId } = await linkFor(request);
    const answer = await raw(request, 'POST', url, ONE_CLICK);
    expect(answer.status, answer.text).toBe(200);
    expect(answer.headers['cache-control']).toContain('no-store');
    const row = await waitForSuppression(request, admin, to);
    expect(row.attributes.address).toBe(to.toLowerCase());
    expect(row.attributes.reason).toBe('UNSUBSCRIBE');
    expect(row.attributes.message).toBe(messageId);
    await clearSuppressions(request, admin, to);
  });

  test('a repeated one-click POST answers 200 and adds no record', async ({ request }) => {
    const { to, url } = await linkFor(request);
    expect((await raw(request, 'POST', url, ONE_CLICK)).status).toBe(200);
    expect((await raw(request, 'POST', url, ONE_CLICK)).status).toBe(200);
    expect(await suppressionsOf(request, admin, to)).toHaveLength(1);
    await clearSuppressions(request, admin, to);
  });

  test('a POST without the one-click body unsubscribes too (the confirmation form)', async ({ request }) => {
    const { to, url } = await linkFor(request);
    const answer = await raw(request, 'POST', url, { headers: { 'Content-Type': 'application/x-www-form-urlencoded' }, body: '' });
    expect(answer.status, answer.text).toBe(200);
    await waitForSuppression(request, admin, to);
    await clearSuppressions(request, admin, to);
  });

  test('GET and HEAD show a confirmation page and write nothing', async ({ request }) => {
    const { to, url } = await linkFor(request);
    const page = await raw(request, 'GET', url);
    expect(page.status, page.text).toBe(200);
    expect(page.headers['content-type']).toMatch(/^text\/html; charset=utf-8/i);
    expect(page.headers['cache-control']).toContain('no-store');
    expect(page.headers['referrer-policy']).toBe('no-referrer');
    expect(page.headers['x-robots-tag']).toBe('noindex');
    const csp = page.headers['content-security-policy'] ?? '';
    expect(csp).toContain('sandbox allow-forms');
    expect(csp).toContain("default-src 'none'");
    expect(csp).toContain("frame-ancestors 'none'");
    expect(csp).toMatch(/form-action [^;]*\/notify\/unsubscribe/);
    expect(page.text).toMatch(/<form method="post">/);
    expect(page.text).not.toMatch(/<form[^>]*action=/);
    expect(page.text).not.toContain(new URL(url).searchParams.get('t') as string);
    expect(page.text).not.toContain(to);
    const head = await raw(request, 'HEAD', url);
    expect(head.status).toBe(200);
    await new Promise((resolve) => setTimeout(resolve, 2000));
    expect(await suppressionsOf(request, admin, to)).toEqual([]);
  });

  test('a tampered, empty or missing token is 400 on GET and POST and writes nothing', async ({ request }) => {
    const { to, url } = await linkFor(request);
    const bare = new URL(url);
    bare.search = '';
    const empty = new URL(bare.toString());
    empty.searchParams.set('t', '');
    for (const bad of [tampered(url), bare.toString(), empty.toString()]) {
      const get = await raw(request, 'GET', bad);
      expect(get.status, `GET ${bad}`).toBe(400);
      expect(get.headers['content-type']).toMatch(/^text\/html/i);
      const post = await raw(request, 'POST', bad, ONE_CLICK);
      expect(post.status, `POST ${bad}`).toBe(400);
    }
    expect(await suppressionsOf(request, admin, to)).toEqual([]);
  });

  test("tenant A's link posted on tenant B's path is 400 and writes nothing in either tenant", async ({ request }) => {
    const b: Client = need(tenantB, 'needs TENANT_B_BASE_URL and TENANT_B_TOKEN');
    const { to, url } = await linkFor(request);
    const token = new URL(url).searchParams.get('t') as string;
    const onB = `${b.base}/notify/unsubscribe?t=${encodeURIComponent(token)}`;
    expect((await raw(request, 'GET', onB)).status).toBe(400);
    expect((await raw(request, 'POST', onB, ONE_CLICK)).status).toBe(400);
    expect(await suppressionsOf(request, admin, to)).toEqual([]);
    expect(await suppressionsOf(request, b, to)).toEqual([]);
  });

  test('an over-large POST body is 413 and writes nothing', async ({ request }) => {
    const { to, url } = await linkFor(request);
    const answer = await raw(request, 'POST', url, {
      headers: { 'Content-Type': 'application/x-www-form-urlencoded' },
      body: `List-Unsubscribe=One-Click&pad=${'x'.repeat(8192)}`,
    });
    expect(answer.status).toBe(413);
    expect(await suppressionsOf(request, admin, to)).toEqual([]);
  });

  test('a non-transactional send to an unsubscribed address is SUPPRESSED and never mailed', async ({ request }) => {
    const { to, url } = await linkFor(request);
    expect((await raw(request, 'POST', url, ONE_CLICK)).status).toBe(200);
    await waitForSuppression(request, admin, to);
    const again = await send(request, admin, to, news.key);
    expect(again.attributes.status).toBe('SUPPRESSED');
    expect(again.attributes.suppressionReason).toBe('UNSUBSCRIBE');
    const stored = await messageIn(request, admin, again.id, ['SUPPRESSED']);
    expect(stored.attributes.attempts).toBe(0);
    expect(stored.attributes.sentAt ?? null).toBeNull();
    const listed = await call(request, admin, 'GET', `${MESSAGES}?filter%5Bstatus%5D=SUPPRESSED&page%5Bsize%5D=100`);
    expect(listed.status, show(listed)).toBe(200);
    expect(resourcesOf(listed).map((row) => row.id)).toContain(again.id);
    // The first mail is the one Mailpit already holds: the suppressed one never arrives.
    await new Promise((resolve) => setTimeout(resolve, 3000));
    expect(await mailIdsTo(request, to), 'only the first mail').toHaveLength(1);
    await clearSuppressions(request, admin, to);
  });

  test('a transactional send to an unsubscribed address is delivered', async ({ request }) => {
    const to = freshRecipient();
    expect((await addSuppression(request, admin, to, 'UNSUBSCRIBE')).status).toBe(201);
    const sent = await send(request, admin, to, receipt.key);
    expect(sent.attributes.status).toBe('QUEUED');
    await messageIn(request, admin, sent.id, ['SENT']);
    await waitForMail(request, to);
    await clearSuppressions(request, admin, to);
  });

  test('the check ignores the case of the address', async ({ request }) => {
    const to = freshRecipient();
    expect((await addSuppression(request, admin, to, 'MANUAL')).status).toBe(201);
    const [local, domain] = to.split('@');
    const mixed = `${local.toUpperCase()}@${domain.toUpperCase()}`;
    const sent = await send(request, admin, mixed, news.key);
    expect(sent.attributes.status).toBe('SUPPRESSED');
    await expectNoMail(request, to);
    await clearSuppressions(request, admin, to);
  });

  test("an admin's MANUAL suppression stops non-transactional mail, and deleting it lets mail through", async ({ request }) => {
    const to = freshRecipient();
    const created = await addSuppression(request, admin, to);
    expect(created.status, show(created)).toBe(201);
    const blocked = await send(request, admin, to, news.key);
    expect(blocked.attributes.status).toBe('SUPPRESSED');
    expect(blocked.attributes.suppressionReason).toBe('MANUAL');
    await clearSuppressions(request, admin, to);
    const sent = await send(request, admin, to, news.key);
    expect(sent.attributes.status).toBe('QUEUED');
    await waitForMail(request, to);
  });

  test('one record per address: a second create of the same address is 400 VALIDATION_FAILED', async ({ request }) => {
    const to = freshRecipient();
    expect((await addSuppression(request, admin, to)).status).toBe(201);
    const second = await addSuppression(request, admin, to);
    expect(second.status, show(second)).toBe(400);
    expect(JSON.stringify(second.body)).toContain('VALIDATION_FAILED');
    expect(await suppressionsOf(request, admin, to)).toHaveLength(1);
    await clearSuppressions(request, admin, to);
  });

  test('an address with an upper-case letter is refused 400 VALIDATION_FAILED, so one address is one record', async ({ request }) => {
    const to = freshRecipient();
    const [local, domain] = to.split('@');
    const answer = await addSuppression(request, admin, `${local}@${domain.toUpperCase()}`);
    expect(answer.status, show(answer)).toBe(400);
    expect(JSON.stringify(answer.body)).toContain('VALIDATION_FAILED');
    expect(await suppressionsOf(request, admin, to)).toEqual([]);
  });

  test('a member without rights on email-suppressions cannot write it', async ({ request }) => {
    const m = need(member, 'needs MEMBER_TOKEN');
    const answer = await addSuppression(request, m, freshRecipient());
    expect(answer.status, show(answer)).toBe(403);
  });
});
