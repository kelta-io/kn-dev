/**
 * P8.44c: a sandbox writes only to its own members (spec specs/p8/44-data-safety.md, R20 to R23).
 *
 * Mail through the disposable MAILPIT_URL sink, with a template of the sandbox's own. Every case archives
 * its sandbox. Status: written with the spec, not yet run.
 */
import { randomUUID } from 'node:crypto';
import { expect, test, type APIRequestContext, type PlaywrightWorkerArgs } from '@playwright/test';

import { Browser, newPassword } from '../support/auth';
import { mailArrivedWithin, mailIds, needsMailpit, nextLinkMail, setPassword } from '../support/recovery';
import { admin, api, attrs, createRow, env, isRecord, jsonapi, show, writeTenantSetting, type Client } from '../support/sign-in';
import { archive, forSandbox, ownEmail, sandbox, signInToSandbox } from '../support/sandbox';
import { forSlice } from '../support/slices';

const MODE = 'notify.delivery.mode';
const MESSAGES = '/api/notify/email-messages';
const SETTLED = ['SENT', 'FAILED', 'SUPPRESSED'];

test.describe.configure({ mode: 'serial' });

test.describe('P8.44c sandbox delivery', forSlice('p8/44c'), () => {
  const made: string[] = [];
  const browsers: Browser[] = [];

  test.beforeEach(() => { needsMailpit(); });
  test.afterEach(async ({ request }) => {
    for (const browser of browsers.splice(0)) await browser.dispose();
    for (const id of made.splice(0)) await archive(request, id);
  });

  /** A new sandbox as its first admin, who came in by the mailed invitation. */
  async function inside(playwright: PlaywrightWorkerArgs['playwright'], request: APIRequestContext, copyConfig = false): Promise<{ email: string; slug: string; client: Client }> {
    const email = await ownEmail(request);
    const before = await mailIds(email);
    const box = await sandbox(request, copyConfig);
    made.push(box.id);
    const mail = await nextLinkMail(email, before, 'claim', forSandbox(env.issuer, box.slug));
    const browser = await Browser.open(playwright);
    browsers.push(browser);
    const password = newPassword();
    expect((await setPassword(browser, mail.link, password)).status).toBe(200);
    return { email, slug: box.slug, client: { base: forSandbox(env.apiBase, box.slug), token: await signInToSandbox(browser, box.slug, email, password) } };
  }

  /** Sends a template of `client`'s tenant to `to`; the message once it has settled. */
  async function mailTo(request: APIRequestContext, client: Client, to: string): Promise<Record<string, unknown>> {
    const key = `acc.p844_${randomUUID().slice(0, 8)}`;
    await createRow(request, 'message-templates', {
      key, subject: 'A test', html: '<p>A test</p>', text: 'A test', variables: { type: 'object', properties: {} },
    }, client);
    const sent = await api(request, 'POST', MESSAGES, jsonapi('email-messages', { to, templateKey: key }), client);
    expect(sent.status, show(sent)).toBe(201);
    const id = String(isRecord(sent.body.data) ? sent.body.data.id : '');
    let message: Record<string, unknown> = {};
    await expect.poll(async () => {
      const read = await api(request, 'GET', `${MESSAGES}/${id}`, undefined, client);
      message = isRecord(read.body.data) ? attrs(read.body.data) : {};
      return SETTLED.includes(String(message.status));
    }, { timeout: 60_000 }).toBe(true);
    return message;
  }

  const outsider = (): string => `acc-p844-${randomUUID().slice(0, 8)}@example.com`;

  test("a sandbox's mail to somebody outside is held, and the log says why", async ({ playwright, request }) => {
    const { client } = await inside(playwright, request);
    const to = outsider();
    expect(await mailTo(request, client, to)).toMatchObject({ status: 'SUPPRESSED', suppressionReason: 'delivery-mode' });
    expect(await mailArrivedWithin(to, [])).toBe(false);
  });

  test('a member gets theirs', async ({ playwright, request }) => {
    const { client, email } = await inside(playwright, request);
    const before = await mailIds(email);
    // Addresses compare without case: the person is the same.
    expect(await mailTo(request, client, email.toUpperCase())).toMatchObject({ status: 'SENT' });
    expect(await mailArrivedWithin(email, before)).toBe(true);
  });

  test('an invitation still goes out', async ({ playwright, request }) => {
    const { client, slug } = await inside(playwright, request);
    const to = outsider();
    const user = await createRow(request, 'users', { email: to, firstName: 'Invited', lastName: 'Person', status: 'ACTIVE' }, client);
    const issuer = forSandbox(env.issuer, slug);
    const invited = await api(request, 'POST', '/claim-links', jsonapi('claim-links', { userId: user }), { ...client, base: issuer });
    expect(invited.status, show(invited)).toBe(201);
    expect(await mailArrivedWithin(to, [], 30_000)).toBe(true);
  });

  test("the parent's own mode is not copied", async ({ playwright, request }) => {
    const undo = await writeTenantSetting(request, MODE, 'live');
    try {
      const { client } = await inside(playwright, request, true);
      const setting = await api(request, 'GET', `/api/admin/settings/${MODE}`, undefined, client);
      expect(setting.status, show(setting)).toBe(200);
      expect(attrs(isRecord(setting.body.data) ? setting.body.data : {}).value).toBe('members');
      expect((await api(request, 'GET', `/api/admin/settings/${MODE}`, undefined, admin())).status).toBe(200);
    } finally {
      await undo();
    }
  });
});
