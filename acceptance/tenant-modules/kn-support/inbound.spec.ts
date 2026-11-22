/**
 * kn-support, inbound mail (kn-dev specs/p6/05-support-inbound.md §6, the I cases).
 *
 * The platform admin registers kn-support through the module fixture's proxy; tenant A's admin
 * (and tenant B's, when it is configured) installs it in `beforeAll` and creates the credentials
 * `inbound-hmac`, `reply-token` and `ses-s3` through core's credentials API; `afterAll` deletes
 * them and uninstalls with `removeData`. SES deliveries are signed by the suite's SNS fixture
 * (`support/sns-fixture.ts`), its mail inline or first put into MinIO's `ses-inbound`; HMAC
 * deliveries are signed by `support/support.ts`. Raw mails are the files in `fixtures/`.
 *
 * The cases skip without `KN_SUPPORT_URL` and `PLATFORM_*`, and until slice p6/05 is built; the
 * S3 cases also skip without `MINIO_URL`, the cross-tenant cases without tenant B. They run in
 * order on one worker and share the installs. A case that changes an install setting restores it
 * in `afterEach`.
 *
 * The two redrive cases (spec C19) run last: `beforeAll` posts their SES deliveries before
 * `ses-s3` exists, so each stays `received` (`source-forbidden`), and the job only takes an event
 * idle for two minutes, which the cases before them use up.
 */
import { randomBytes } from 'node:crypto';

import type { APIRequestContext } from '@playwright/test';

import { admitted, deactivate, profileWith, userOn, type Caller } from '../support/alerting';
import { admin, call, expectError, need, platformAdmin, resourceOf, show, tenantB, until, type Client, type Resource } from '../support/api';
import { forSlice } from '../support/slices';
import {
  badSignature,
  FOREIGN_CERT_URL,
  freshTopicArn,
  snsMessage,
  startSnsFixture,
  type SnsFixture,
  type SnsInput,
} from '../support/sns-fixture';
import {
  AGENT_GRANTS,
  EVENTS,
  INBOUND_HMAC,
  MAILBOXES,
  MESSAGES,
  REPLY_TOKEN,
  SES_BUCKET,
  SES_S3,
  THREADS,
  attachmentsAnswer,
  attachmentsOf,
  createS3Key,
  createSigningKey,
  eventsOf,
  finalEvent,
  freshAddress,
  freshMessageId,
  hmacEventId,
  hmacHeader,
  hmacMail,
  installSupport,
  largeMail,
  mail,
  mailboxMessages,
  mailboxKey,
  mailWithAttachments,
  messagesOf,
  minioUrl,
  nestingBomb,
  newMailbox,
  objectKey,
  partBomb,
  patchMailbox,
  postHmac,
  postInbound,
  postSns,
  putSesObject,
  record,
  registerSupport,
  relatedId,
  removeSupport,
  replyAddress,
  routedMessage,
  runRedrive,
  sesReceived,
  sesSetupNotification,
  setSettings,
  signingKey,
  slugOf,
  supportUnavailable,
  tenantIdOf,
  threadOf,
  threadsOf,
  updateCredential,
  type Answer,
  type TenantInstall,
  type Verdicts,
} from '../support/support';
import { expect, test } from '../support/test';

test.describe('kn-support: inbound mail (spec p6/05)', forSlice('p6/05'), () => {
  test.describe.configure({ mode: 'serial' });

  let context: APIRequestContext | null = null;
  let fixture: SnsFixture | null = null;
  let versionId: string | null = null;
  let tenantA: TenantInstall | null = null;
  let tenantBInstall: TenantInstall | null = null;
  let hmacSecret = '';
  let replySecret = '';
  let tenantAId = '';
  /** An SES mailbox and its topic, for the SES cases that need no mailbox of their own. */
  let ses: Resource;
  let topic = '';
  /** An HMAC mailbox, likewise. */
  let hmac: Resource;
  let agent: Caller;
  let outsider: Caller;
  const users: string[] = [];
  let settingsChanged = false;
  /** The redrive cases' deliveries (spec C19), posted before `ses-s3` exists. */
  const redrive = { mailbox: null as Resource | null, stored: '', missing: '', postedAt: 0 };

  test.beforeAll(async ({ playwright, moduleFixture }) => {
    const why = supportUnavailable(platformAdmin);
    test.skip(why !== null, why ?? '');
    test.setTimeout(300_000);
    context = await playwright.request.newContext();
    fixture = await startSnsFixture();
    versionId = await registerSupport(context, platformAdmin as Client, moduleFixture);
    const installed = await installSupport(context, admin, versionId);
    tenantA = { client: admin, installId: installed.installId, credentials: new Map() };
    tenantAId = await tenantIdOf(context, admin);
    hmacSecret = signingKey();
    replySecret = signingKey();
    tenantA.credentials.set(INBOUND_HMAC, await createSigningKey(context, admin, INBOUND_HMAC, hmacSecret));
    tenantA.credentials.set(REPLY_TOKEN, await createSigningKey(context, admin, REPLY_TOKEN, replySecret));
    topic = freshTopicArn();
    ses = await newMailbox(context, admin, { provider: 'ses', sesTopicArn: topic });
    hmac = await newMailbox(context, admin, { provider: 'hmac' });
    if (minioUrl !== null) {
      // C19: two S3 deliveries while the install has no `ses-s3`: each stays `received`.
      const redriveTopic = freshTopicArn();
      redrive.mailbox = await newMailbox(context, admin, { provider: 'ses', sesTopicArn: redriveTopic });
      redrive.stored = objectKey();
      redrive.missing = objectKey();
      await putSesObject(context, redrive.stored, mail('plain.eml', { subject: 'Redriven mail' }));
      for (const key of [redrive.stored, redrive.missing]) {
        const envelope = snsMessage({ type: 'Notification', topicArn: redriveTopic, message: sesReceived({ s3: { bucket: SES_BUCKET, key } }) });
        const answer = await postSns(context, admin, String(redrive.mailbox.attributes.key), envelope);
        expect(answer.status, `an S3 delivery waits for its key: ${answer.text}`).toBe(200);
      }
      redrive.postedAt = Date.now();
    }
    tenantA.credentials.set(SES_S3, await createS3Key(context, admin));
    if (tenantB !== null) {
      const other = await installSupport(context, tenantB, versionId);
      tenantBInstall = { client: tenantB, installId: other.installId, credentials: new Map() };
      // One secret in both tenants (spec C10: the slug in the signed text keeps them apart).
      tenantBInstall.credentials.set(INBOUND_HMAC, await createSigningKey(context, tenantB, INBOUND_HMAC, hmacSecret));
    }
    const agentProfile = await profileWith(context, AGENT_GRANTS, ['KN_FILES__USE']);
    agent = await userOn(context, agentProfile, 'INTERNAL', 'agent');
    const plainProfile = await profileWith(context, {});
    outsider = await userOn(context, plainProfile, 'INTERNAL', 'user without the support grants');
    users.push(agent.userId, outsider.userId);
    await admitted(context, agent.client, `/api/${THREADS}?page[size]=1`);
    await admitted(context, outsider.client, '/api/me');
  });

  test.afterEach(async ({ request }) => {
    if (!settingsChanged || tenantA === null) return;
    await setSettings(request, admin, tenantA.installId, {});
    settingsChanged = false;
  });

  test.afterAll(async () => {
    if (context === null) return;
    for (const user of users) await deactivate(context, user);
    await removeSupport(context, tenantBInstall);
    await removeSupport(context, tenantA);
    if (platformAdmin !== null && versionId !== null) await call(context, platformAdmin, 'DELETE', `/api/admin/module-versions/${versionId}`);
    if (fixture !== null) await fixture.close();
    await context.dispose();
  });

  // -------------------------------------------------------------------------------------------
  // Helpers of this file
  // -------------------------------------------------------------------------------------------

  function keyOf(mailbox: Resource): string {
    return String(mailbox.attributes.key);
  }

  /** A signed SNS notification of `message` on `topicArn`. */
  function notification(topicArn: string, message: string, extra: Partial<SnsInput> = {}): Record<string, string> {
    return snsMessage({ type: 'Notification', topicArn, message, ...extra });
  }

  /** An SES delivery of `raw` inline to `mailbox` on `topicArn`; returns the answer and its MessageId. */
  async function sesInline(
    request: APIRequestContext,
    mailbox: Resource,
    topicArn: string,
    raw: Buffer,
    options: { verdicts?: Verdicts; recipients?: string[] } = {},
  ): Promise<{ answer: Answer; messageId: string }> {
    const envelope = notification(topicArn, sesReceived({ content: raw, verdicts: options.verdicts, recipients: options.recipients }));
    return { answer: await postSns(request, admin, keyOf(mailbox), envelope), messageId: envelope.MessageId };
  }

  /** An inline SES mail to the shared mailbox; returns its routed message and thread. */
  async function sesMail(
    request: APIRequestContext,
    raw: Buffer,
    options: { verdicts?: Verdicts; recipients?: string[]; mailbox?: Resource; topicArn?: string } = {},
  ): Promise<{ event: Resource; message: Resource; thread: Resource }> {
    const mailbox = options.mailbox ?? ses;
    const sent = await sesInline(request, mailbox, options.topicArn ?? topic, raw, options);
    expect(sent.answer.status, sent.answer.text).toBe(200);
    const event = await finalEvent(request, mailbox.id, sent.messageId);
    const message = await routedMessage(request, event);
    return { event, message, thread: await threadOf(request, message) };
  }

  /** An HMAC mail to the shared mailbox (or `mailbox`). */
  function hmacTo(request: APIRequestContext, raw: Buffer, mailbox: Resource = hmac) {
    return hmacMail(request, admin, mailbox, raw, hmacSecret);
  }

  /** A fresh HMAC mailbox with `extra` attributes. */
  function hmacMailbox(request: APIRequestContext, extra: Record<string, unknown> = {}): Promise<Resource> {
    return newMailbox(request, admin, { provider: 'hmac', extra });
  }

  /** Changes tenant A's install settings; `afterEach` restores the defaults. */
  async function settings(request: APIRequestContext, values: Record<string, unknown>): Promise<void> {
    settingsChanged = true;
    await setSettings(request, admin, (tenantA as TenantInstall).installId, values);
  }

  // -------------------------------------------------------------------------------------------
  // R2, R25, C7: routing
  // -------------------------------------------------------------------------------------------

  test('an unknown mailbox key is 404, and recipients never choose the mailbox', async ({ request }) => {
    const body = mail('plain.eml');
    for (const key of [mailboxKey('absent'), 'Not-A-Key', 'a'.repeat(64)]) {
      const answer = await postHmac(request, admin, key, body, hmacSecret);
      expect(answer.status, `${key}: ${answer.text}`).toBe(404);
      expect(answer.text, 'every answer has no body').toBe('');
    }
    const other = await hmacMailbox(request);
    const raw = mail('plain.eml', { to: String(other.attributes.address) });
    const headers = `Delivered-To: ${other.attributes.address}\nX-Original-To: ${other.attributes.address}\n`;
    const { thread } = await hmacTo(request, mail('plain.eml', { to: String(other.attributes.address), headers }));
    expect(relatedId(thread, 'mailbox')).toBe(hmac.id);
    const { thread: second } = await hmacTo(request, raw);
    expect(relatedId(second, 'mailbox')).toBe(hmac.id);
    expect(await threadsOf(request, other.id)).toEqual([]);
  });

  test("tenant A's mailbox key under tenant B's slug is 404", async ({ request }) => {
    const client = need(tenantB, 'needs TENANT_B_BASE_URL and TENANT_B_TOKEN');
    const body = mail('plain.eml');
    for (const signedSlug of [slugOf(admin), slugOf(client)]) {
      const answer = await postHmac(request, client, keyOf(hmac), body, hmacSecret, { slug: signedSlug });
      expect(answer.status, answer.text).toBe(404);
    }
    const sesAnswer = await postSns(request, client, keyOf(ses), notification(topic, sesReceived({ content: body })));
    expect(sesAnswer.status, sesAnswer.text).toBe(404);
    expect((await eventsOf(request, hmac.id)).filter((event) => event.attributes.providerEventId === hmacEventId(body))).toEqual([]);
  });

  // -------------------------------------------------------------------------------------------
  // R5, R6, C8: SES through SNS, verification
  // -------------------------------------------------------------------------------------------

  test('ses: a bad signature is 403 and records nothing', async ({ request }) => {
    const mailbox = await newMailbox(request, admin, { provider: 'ses', sesTopicArn: topic.replace(/[0-9a-f]{8}$/, randomBytes(4).toString('hex')) });
    const arn = String(mailbox.attributes.sesTopicArn);
    const answer = await postSns(request, admin, keyOf(mailbox), badSignature(notification(arn, sesReceived({ content: mail('plain.eml') }))));
    expect(answer.status, answer.text).toBe(403);
    expect(answer.text).toBe('');
    expect(await eventsOf(request, mailbox.id)).toEqual([]);
    expect(await threadsOf(request, mailbox.id)).toEqual([]);
  });

  test("ses: another topic than the mailbox's is 403, also one pinned on another mailbox", async ({ request }) => {
    const otherTopic = freshTopicArn();
    const other = await newMailbox(request, admin, { provider: 'ses', sesTopicArn: otherTopic });
    const mailbox = await newMailbox(request, admin, { provider: 'ses', sesTopicArn: freshTopicArn() });
    for (const arn of [freshTopicArn(), otherTopic, topic]) {
      const answer = await postSns(request, admin, keyOf(mailbox), notification(arn, sesReceived({ content: mail('plain.eml') })));
      expect(answer.status, `${arn}: ${answer.text}`).toBe(403);
    }
    expect(await eventsOf(request, mailbox.id)).toEqual([]);
    expect(await eventsOf(request, other.id)).toEqual([]);
  });

  test('ses: SignatureVersion 1 is 403 under the default; the install setting admits it', async ({ request }) => {
    const v1 = () => postSns(request, admin, keyOf(ses), notification(topic, sesSetupNotification(), { signatureVersion: '1' }));
    const refused = await v1();
    expect(refused.status, refused.text).toBe(403);
    await settings(request, { 'sns-min-signature-version': 1 });
    const admitted1 = await until(v1, (answer) => answer.status === 200, 30_000);
    expect(admitted1.status, admitted1.text).toBe(200);
  });

  test('ses: a stale Timestamp is 403', async ({ request }) => {
    const old = new Date(Date.now() - 2 * 3600_000).toISOString();
    const answer = await postSns(request, admin, keyOf(ses), notification(topic, sesReceived({ content: mail('plain.eml') }), { timestamp: old }));
    expect(answer.status, answer.text).toBe(403);
    const ahead = new Date(Date.now() + 600_000).toISOString();
    const future = await postSns(request, admin, keyOf(ses), notification(topic, sesReceived({ content: mail('plain.eml') }), { timestamp: ahead }));
    expect(future.status, `more than 300 s ahead: ${future.text}`).toBe(403);
  });

  test('ses: a certificate URL on an unlisted host is 403 and never fetched', async ({ request }) => {
    const path = `/SimpleNotificationService-${randomBytes(4).toString('hex')}.pem`;
    for (const url of [FOREIGN_CERT_URL, `https://sns-fixture.example.com:8444${path}`, `http://sns-fixture:8444${path}`]) {
      const answer = await postSns(request, admin, keyOf(ses), notification(topic, sesReceived({ content: mail('plain.eml') }), { signingCertUrl: url }));
      expect(answer.status, `${url}: ${answer.text}`).toBe(403);
    }
    expect((fixture as SnsFixture).hits(path), 'the fixture was never asked for the certificate').toBe(0);
  });

  test('ses: a body that is not an SNS message is 400; over 524288 bytes is 413', async ({ request }) => {
    const headers = { 'Content-Type': 'text/plain; charset=UTF-8' };
    for (const body of ['not json', '{"hello":"world"}', '[]']) {
      const answer = await postInbound(request, admin.base, keyOf(ses), body, headers);
      expect(answer.status, `${body}: ${answer.text}`).toBe(400);
    }
    const large = notification(topic, sesReceived({ content: largeMail(600_000) }));
    const answer = await postInbound(request, admin.base, keyOf(ses), JSON.stringify(large), headers);
    expect(answer.status, answer.text).toBe(413);
  });

  test('ses: a subscription confirmation is confirmed once; an unsigned one is 403 and never fetched', async ({ request }) => {
    const confirmPath = `/confirm/${randomBytes(6).toString('hex')}`;
    const envelope = snsMessage({ type: 'SubscriptionConfirmation', topicArn: topic, message: 'confirm', subscribePath: confirmPath });
    const answer = await postSns(request, admin, keyOf(ses), envelope);
    expect(answer.status, answer.text).toBe(200);
    expect((fixture as SnsFixture).hits(confirmPath)).toBe(1);
    const forgedPath = `/confirm/${randomBytes(6).toString('hex')}`;
    const forged = badSignature(snsMessage({ type: 'SubscriptionConfirmation', topicArn: topic, message: 'confirm', subscribePath: forgedPath }));
    const refused = await postSns(request, admin, keyOf(ses), forged);
    expect(refused.status, refused.text).toBe(403);
    expect((fixture as SnsFixture).hits(forgedPath)).toBe(0);
    expect((fixture as SnsFixture).hits(confirmPath), 'still one fetch').toBe(1);
  });

  test('ses: an unsubscribe confirmation is 200 and fetches nothing', async ({ request }) => {
    const unsubscribePath = `/confirm/${randomBytes(6).toString('hex')}`;
    const envelope = snsMessage({ type: 'UnsubscribeConfirmation', topicArn: topic, message: 'unsubscribed', subscribePath: unsubscribePath });
    const answer = await postSns(request, admin, keyOf(ses), envelope);
    expect(answer.status, answer.text).toBe(200);
    expect((fixture as SnsFixture).hits(unsubscribePath)).toBe(0);
  });

  test('ses: the setup notification is 200 and creates nothing', async ({ request }) => {
    const arn = freshTopicArn();
    const mailbox = await newMailbox(request, admin, { provider: 'ses', sesTopicArn: arn });
    for (const message of [sesSetupNotification(), JSON.stringify({ notificationType: 'Bounce', bounce: {} }), JSON.stringify({ eventType: 'Delivery' })]) {
      const answer = await postSns(request, admin, keyOf(mailbox), notification(arn, message));
      expect(answer.status, `${message}: ${answer.text}`).toBe(200);
    }
    expect(await eventsOf(request, mailbox.id)).toEqual([]);
    expect(await threadsOf(request, mailbox.id)).toEqual([]);
  });

  // -------------------------------------------------------------------------------------------
  // R8, C9: the SES notification
  // -------------------------------------------------------------------------------------------

  test('ses: inline content becomes a thread with its message', async ({ request }) => {
    const from = freshAddress('inline');
    const subject = `Inline ${randomBytes(4).toString('hex')}`;
    const { event, message, thread } = await sesMail(request, mail('plain.eml', { from, subject, body: 'The inline body.' }));
    expect(event.attributes.provider).toBe('ses');
    expect(event.attributes.attempts).toBe(1);
    expect(message.attributes.direction).toBe('inbound');
    expect(message.attributes.fromAddress).toBe(from);
    expect(String(message.attributes.bodyText)).toContain('The inline body.');
    expect(thread.attributes.subject).toBe(subject);
    expect(thread.attributes.requesterEmail).toBe(from);
    expect(thread.attributes.status).toBe('open');
    expect(thread.attributes.needsReply).toBe(true);
    expect(thread.attributes.messageCount).toBe(1);
    expect(relatedId(thread, 'originEvent')).toBe(event.id);
    expect(relatedId(message, 'inboundEvent')).toBe(event.id);
  });

  test('ses: an S3 action notification reads the mail from the bucket', async ({ request }) => {
    test.skip(minioUrl === null, 'needs MINIO_URL: the Phase 6 test overlay MinIO (spec p6/05 C27)');
    const key = objectKey();
    const subject = `Stored ${randomBytes(4).toString('hex')}`;
    await putSesObject(request, key, mail('plain.eml', { subject, body: 'The stored body.' }));
    const envelope = notification(topic, sesReceived({ s3: { bucket: SES_BUCKET, key } }));
    const answer = await postSns(request, admin, keyOf(ses), envelope);
    expect(answer.status, answer.text).toBe(200);
    const event = await finalEvent(request, ses.id, envelope.MessageId);
    expect(event.attributes.sourceBucket).toBe(SES_BUCKET);
    expect(event.attributes.sourceKey).toBe(key);
    const message = await routedMessage(request, event);
    expect(String(message.attributes.bodyText)).toContain('The stored body.');
    expect((await threadOf(request, message)).attributes.subject).toBe(subject);
  });

  test("ses: a notification naming another bucket than the mailbox's is failed bucket-not-pinned", async ({ request }) => {
    const envelope = notification(topic, sesReceived({ s3: { bucket: 'kn-files', key: objectKey() } }));
    const answer = await postSns(request, admin, keyOf(ses), envelope);
    expect(answer.status, answer.text).toBe(200);
    const event = await finalEvent(request, ses.id, envelope.MessageId);
    expect(event.attributes.status).toBe('failed');
    expect(event.attributes.reason).toBe('bucket-not-pinned');
    expect(relatedId(event, 'message')).toBeNull();
  });

  test('ses: an objectKey with a dot segment, an empty segment or a control character is failed bad-object-key and fetches nothing', async ({ request }) => {
    for (const key of ['inbound/../kn-files/t/x', 'inbound/./x', 'inbound//x', '/inbound/x', 'inbound/x\u0001y']) {
      const envelope = notification(topic, sesReceived({ s3: { bucket: SES_BUCKET, key } }));
      const answer = await postSns(request, admin, keyOf(ses), envelope);
      expect(answer.status, `${JSON.stringify(key)}: ${answer.text}`).toBe(200);
      const event = await finalEvent(request, ses.id, envelope.MessageId);
      expect(event.attributes.status, JSON.stringify(key)).toBe('failed');
      expect(event.attributes.reason, JSON.stringify(key)).toBe('bad-object-key');
      expect(event.attributes.rawSize ?? null, 'nothing was read').toBeNull();
    }
  });

  // -------------------------------------------------------------------------------------------
  // R9, C10, C20: the HMAC sender
  // -------------------------------------------------------------------------------------------

  test('hmac: a signed post becomes a thread', async ({ request }) => {
    const from = freshAddress('hmac');
    const body = mail('plain.eml', { from, body: 'Posted by an HMAC sender.' });
    const { event, message, thread } = await hmacTo(request, body);
    expect(event.attributes.provider).toBe('hmac');
    expect(event.attributes.providerEventId).toBe(hmacEventId(body));
    expect(event.attributes.rawSize).toBe(body.length);
    expect(String(message.attributes.bodyText)).toContain('Posted by an HMAC sender.');
    expect(thread.attributes.requesterEmail).toBe(from);
  });

  test('hmac: no header, a bad header, a stale t or a wrong signature is 401', async ({ request }) => {
    const body = mail('plain.eml');
    const key = keyOf(hmac);
    const now = Math.floor(Date.now() / 1000);
    const good = hmacHeader(hmacSecret, slugOf(admin), key, body, now);
    const headers: (string | null)[] = [
      null,
      'v1=00',
      `t=${now}`,
      `t=abc,v1=${'0'.repeat(64)}`,
      `t=${now},v1=${'0'.repeat(63)}`,
      `t=${now},t=${now},${good.split(',')[1]}`,
      hmacHeader(hmacSecret, slugOf(admin), key, body, now - 3600),
      hmacHeader(hmacSecret, slugOf(admin), key, body, now + 3600),
      hmacHeader(signingKey(), slugOf(admin), key, body, now),
      hmacHeader(hmacSecret, slugOf(admin), key, Buffer.concat([body, Buffer.from('x')]), now),
    ];
    for (const header of headers) {
      const answer = await postHmac(request, admin, key, body, hmacSecret, { header });
      expect(answer.status, `${header}: ${answer.text}`).toBe(401);
      expect(answer.text).toBe('');
    }
    expect((await eventsOf(request, hmac.id)).filter((event) => event.attributes.providerEventId === hmacEventId(body))).toEqual([]);
  });

  test("hmac: a signature for another mailbox's key is 401", async ({ request }) => {
    const other = await hmacMailbox(request);
    const body = mail('plain.eml');
    const answer = await postHmac(request, admin, keyOf(hmac), body, hmacSecret, { signedKey: keyOf(other) });
    expect(answer.status, answer.text).toBe(401);
    const right = await postHmac(request, admin, keyOf(other), body, hmacSecret);
    expect(right.status, `the same signature where it belongs: ${right.text}`).toBe(200);
  });

  test("hmac: a signature for the same key under another tenant's slug is 401, with one secret in both", async ({ request }) => {
    const client = need(tenantB, 'needs TENANT_B_BASE_URL and TENANT_B_TOKEN');
    const key = mailboxKey('shared');
    const inA = await hmacMailbox(request, { key });
    const inB = await newMailbox(request, client, { provider: 'hmac', key });
    const body = mail('plain.eml');
    const replayed = await postHmac(request, client, key, body, hmacSecret, { slug: slugOf(admin) });
    expect(replayed.status, `tenant A's signature at tenant B: ${replayed.text}`).toBe(401);
    const back = await postHmac(request, admin, key, body, hmacSecret, { slug: slugOf(client) });
    expect(back.status, `tenant B's signature at tenant A: ${back.text}`).toBe(401);
    const own = await postHmac(request, client, key, body, hmacSecret);
    expect(own.status, `tenant B's own signature: ${own.text}`).toBe(200);
    expect((await eventsOf(request, inB.id, client)).length).toBe(1);
    expect(await eventsOf(request, inA.id)).toEqual([]);
  });

  test('hmac: the previous secret verifies until previousUntil, then is 401', async ({ request }) => {
    test.setTimeout(240_000);
    const old = hmacSecret;
    const current = signingKey();
    const until_ = new Date(Date.now() + 45_000);
    const credential = (tenantA as TenantInstall).credentials.get(INBOUND_HMAC) as string;
    await updateCredential(request, admin, credential, { previousUntil: until_.toISOString() }, { current, previous: old });
    hmacSecret = current;
    const post = (secret: string) => postHmac(request, admin, keyOf(hmac), mail('plain.eml'), secret);
    // A rotation is read within the cache's minute; a mismatch refetches at most every 10 s.
    const fresh = await until(() => post(current), (answer) => answer.status === 200, 75_000);
    expect(fresh.status, `the new current key: ${fresh.text}`).toBe(200);
    const overlap = await post(old);
    expect(overlap.status, `the previous key before previousUntil: ${overlap.text}`).toBe(200);
    await new Promise((resolve) => setTimeout(resolve, Math.max(0, until_.getTime() - Date.now() + 2_000)));
    const expired = await post(old);
    expect(expired.status, `the previous key after previousUntil: ${expired.text}`).toBe(401);
    const still = await post(current);
    expect(still.status, still.text).toBe(200);
  });

  // -------------------------------------------------------------------------------------------
  // R10, C11: the ledger and the dedupe
  // -------------------------------------------------------------------------------------------

  test('a repeated SNS MessageId is 200 and stores one message', async ({ request }) => {
    const envelope = notification(topic, sesReceived({ content: mail('plain.eml') }));
    for (let attempt = 0; attempt < 3; attempt++) {
      const answer = await postSns(request, admin, keyOf(ses), envelope);
      expect(answer.status, answer.text).toBe(200);
    }
    const events = (await eventsOf(request, ses.id)).filter((event) => event.attributes.providerEventId === envelope.MessageId);
    expect(events.length).toBe(1);
    const message = await routedMessage(request, events[0]);
    expect((await mailboxMessages(request, ses.id)).filter((row) => row.attributes.messageId === message.attributes.messageId).length).toBe(1);
  });

  test('a repeated hmac body is 200 and stores one message', async ({ request }) => {
    const body = mail('plain.eml');
    for (let attempt = 0; attempt < 3; attempt++) {
      const answer = await postHmac(request, admin, keyOf(hmac), body, hmacSecret);
      expect(answer.status, answer.text).toBe(200);
    }
    const events = (await eventsOf(request, hmac.id)).filter((event) => event.attributes.providerEventId === hmacEventId(body));
    expect(events.length).toBe(1);
    const message = await routedMessage(request, events[0]);
    expect((await mailboxMessages(request, hmac.id)).filter((row) => row.attributes.messageId === message.attributes.messageId).length).toBe(1);
  });

  test('the same Message-ID from the same sender in a new delivery is a duplicate event', async ({ request }) => {
    const input = { from: freshAddress('dup'), messageId: freshMessageId(), subject: 'Same mail', body: 'The same content.' };
    const first = await hmacTo(request, mail('plain.eml', input));
    // Another delivery of the same mail: a relay added a header, so the body (and the event id) differ.
    const again = mail('plain.eml', { ...input, headers: 'X-Relay-Trace: second hop\n' });
    const answer = await postHmac(request, admin, keyOf(hmac), again, hmacSecret);
    expect(answer.status, answer.text).toBe(200);
    const event = await finalEvent(request, hmac.id, hmacEventId(again));
    expect(event.attributes.status).toBe('duplicate');
    expect(event.attributes.reason).toBe('duplicate-message');
    expect(relatedId(event, 'message')).toBe(first.message.id);
    expect((await messagesOf(request, first.thread.id)).length).toBe(1);
  });

  test('the same Message-ID from another sender is a new message', async ({ request }) => {
    const messageId = freshMessageId();
    const first = await hmacTo(request, mail('plain.eml', { messageId, from: freshAddress('one'), body: 'Same content.' }));
    const second = await hmacTo(request, mail('plain.eml', { messageId, from: freshAddress('two'), body: 'Same content.' }));
    expect(second.event.attributes.status).toBe('routed');
    expect(second.message.id).not.toBe(first.message.id);
  });

  test('the same Message-ID and sender with other content is a new message', async ({ request }) => {
    const input = { messageId: freshMessageId(), from: freshAddress('same') };
    const first = await hmacTo(request, mail('plain.eml', { ...input, body: 'The first content.' }));
    const second = await hmacTo(request, mail('plain.eml', { ...input, body: 'Other content entirely.' }));
    expect(second.event.attributes.status).toBe('routed');
    expect(second.message.id).not.toBe(first.message.id);
  });

  test('ses: mail that fails DMARC never dedupes and never joins by subject', async ({ request }) => {
    const input = { messageId: freshMessageId(), from: freshAddress('dmarc'), subject: `Forged ${randomBytes(3).toString('hex')}`, body: 'Same.' };
    const verdicts: Verdicts = { spf: 'FAIL', dkim: 'FAIL', dmarc: 'FAIL', spam: 'PASS', virus: 'PASS', dmarcPolicy: 'reject' };
    const first = await sesMail(request, mail('plain.eml', input), { verdicts });
    const second = await sesMail(request, mail('plain.eml', input), { verdicts });
    expect(second.event.attributes.status, 'not a duplicate').toBe('routed');
    expect(second.message.id).not.toBe(first.message.id);
    expect(second.thread.id, 'not joined by subject').not.toBe(first.thread.id);
  });

  test('two concurrent deliveries of one event store one thread and one message', async ({ request }) => {
    const arn = freshTopicArn();
    const mailbox = await newMailbox(request, admin, { provider: 'ses', sesTopicArn: arn });
    const envelope = notification(arn, sesReceived({ content: mail('with-attachment.eml') }));
    const answers = await Promise.all([0, 1, 2].map(() => postSns(request, admin, keyOf(mailbox), envelope)));
    for (const answer of answers) expect([200, 502, 503], answer.text).toContain(answer.status);
    const settled = await until(() => postSns(request, admin, keyOf(mailbox), envelope), (answer) => answer.status === 200, 90_000);
    expect(settled.status, settled.text).toBe(200);
    const event = await finalEvent(request, mailbox.id, envelope.MessageId);
    expect(event.attributes.status).toBe('routed');
    expect((await eventsOf(request, mailbox.id)).length).toBe(1);
    expect((await threadsOf(request, mailbox.id)).length).toBe(1);
    expect((await mailboxMessages(request, mailbox.id)).length).toBe(1);
    const message = await routedMessage(request, event);
    expect((await attachmentsOf(request, MESSAGES, message.id)).length).toBe(1);
    expect((await attachmentsOf(request, EVENTS, event.id)).length, 'one raw copy').toBe(1);
  });

  test('an 8-bit (Latin-1) mail stores its raw copy as message/rfc822', async ({ request }) => {
    const body = mail('latin1.eml');
    const { event, message } = await hmacTo(request, body);
    expect(String(message.attributes.bodyText)).toContain('café crème');
    const copies = await attachmentsOf(request, EVENTS, event.id);
    expect(copies.length, JSON.stringify(copies)).toBe(1);
    expect(copies[0].attributes.name).toBe('message.eml');
    expect(copies[0].attributes.status).toBe('STORED');
    expect(copies[0].attributes.contentType).toBe('message/rfc822');
    expect(copies[0].attributes.size).toBe(body.length);
  });

  // -------------------------------------------------------------------------------------------
  // R12, C11, C12: limits
  // -------------------------------------------------------------------------------------------

  test('a part bomb or a nesting bomb is failed too-complex', async ({ request }) => {
    for (const body of [partBomb(1001), nestingBomb(22)]) {
      const answer = await postHmac(request, admin, keyOf(hmac), body, hmacSecret);
      expect(answer.status, answer.text).toBe(200);
      const event = await finalEvent(request, hmac.id, hmacEventId(body));
      expect(event.attributes.status).toBe('failed');
      expect(event.attributes.reason).toBe('too-complex');
    }
    const fine = await hmacTo(request, nestingBomb(5));
    expect(fine.event.attributes.status, 'a few levels are fine').toBe('routed');
  });

  test('a mail over maxMessageBytes is failed too-large', async ({ request }) => {
    const mailbox = await hmacMailbox(request, { maxMessageBytes: 4096 });
    const body = largeMail(8192);
    const answer = await postHmac(request, admin, keyOf(mailbox), body, hmacSecret);
    expect(answer.status, answer.text).toBe(200);
    const event = await finalEvent(request, mailbox.id, hmacEventId(body));
    expect(event.attributes.status).toBe('failed');
    expect(event.attributes.reason).toBe('too-large');
    expect(await threadsOf(request, mailbox.id)).toEqual([]);
  });

  test('attachments beyond maxAttachments or over maxAttachmentBytes are dropped and counted', async ({ request }) => {
    const mailbox = await hmacMailbox(request, { maxAttachments: 2, maxAttachmentBytes: 1000 });
    const { message } = await hmacTo(request, mailWithAttachments([200, 200, 4000, 200]), mailbox);
    expect(message.attributes.attachmentsDropped, JSON.stringify(message.attributes)).toBe(2);
    const kept = await attachmentsOf(request, MESSAGES, message.id);
    expect(kept.length, JSON.stringify(kept)).toBe(2);
    expect(kept.map((part) => part.attributes.name).sort()).toEqual(['part-0.png', 'part-1.png']);
  });

  // -------------------------------------------------------------------------------------------
  // C7: an inactive mailbox
  // -------------------------------------------------------------------------------------------

  test('an inactive mailbox records an ignored event after verification, and a forgery to it is still refused', async ({ request }) => {
    const mailbox = await hmacMailbox(request);
    await patchMailbox(request, admin, mailbox.id, { active: false });
    const body = mail('plain.eml');
    const forged = await postHmac(request, admin, keyOf(mailbox), body, signingKey());
    expect(forged.status, forged.text).toBe(401);
    expect(await eventsOf(request, mailbox.id)).toEqual([]);
    const answer = await postHmac(request, admin, keyOf(mailbox), body, hmacSecret);
    expect(answer.status, answer.text).toBe(200);
    const event = await finalEvent(request, mailbox.id, hmacEventId(body));
    expect(event.attributes.status).toBe('ignored');
    expect(event.attributes.reason).toBe('mailbox-inactive');
    expect(await threadsOf(request, mailbox.id)).toEqual([]);
  });

  // -------------------------------------------------------------------------------------------
  // R13–R17, C12, C13: parsing and sanitizing
  // -------------------------------------------------------------------------------------------

  test('multipart/alternative keeps the last text and html parts', async ({ request }) => {
    const { message } = await hmacTo(request, mail('alternative.eml'));
    expect(String(message.attributes.bodyText)).toContain('last text part');
    expect(String(message.attributes.bodyText)).not.toContain('first text part');
    expect(String(message.attributes.bodyHtml)).toContain('last html part');
    expect(String(message.attributes.bodyHtml)).not.toContain('first html part');
  });

  test('a filename on a text part makes it an attachment, not the body', async ({ request }) => {
    const { message } = await hmacTo(request, mail('text-attachment.eml'));
    expect(String(message.attributes.bodyText)).toContain('the body of the mail');
    expect(String(message.attributes.bodyText)).not.toContain('the notes are an attachment');
    const parts = await attachmentsOf(request, MESSAGES, message.id);
    expect(parts.map((part) => part.attributes.name)).toEqual(['notes.txt']);
  });

  test('a forwarded message is one message/rfc822 attachment and its body is not the message', async ({ request }) => {
    const { message } = await hmacTo(request, mail('forwarded.eml'));
    expect(String(message.attributes.bodyText)).toContain('see the forwarded mail below');
    expect(String(message.attributes.bodyText)).not.toContain('the inner body');
    expect(String(message.attributes.subject)).not.toContain('the inner subject');
    const parts = await attachmentsOf(request, MESSAGES, message.id);
    expect(parts.length, JSON.stringify(parts)).toBe(1);
    expect(parts[0].attributes.declaredType).toBe('message/rfc822');
    expect(parts[0].attributes.contentType).toBe('message/rfc822');
  });

  test('encoded-word subjects and names are decoded; bidi and zero-width characters are removed', async ({ request }) => {
    const suffix = randomBytes(3).toString('hex');
    const { message, thread } = await hmacTo(request, mail('encoded.eml', { subject: suffix }));
    const subject = String(message.attributes.subject);
    expect(subject).toBe(`Café report done ${suffix}`);
    expect(String(message.attributes.fromName)).toBe('René Smith');
    for (const text of [subject, String(message.attributes.fromName), String(thread.attributes.subject), String(thread.attributes.requesterName)]) {
      expect(/[​-‏‪-‮⁦-⁩﻿]/.test(text), JSON.stringify(text)).toBe(false);
    }
  });

  test('bulk, bounce, auto-submitted and unattended mail opens a thread that needs no reply', async ({ request }) => {
    const cases: [string, Record<string, unknown>, { headers?: string; from?: string }][] = [
      ['bulk', { bulk: true }, { headers: 'Precedence: bulk\n' }],
      ['list', { bulk: true }, { headers: 'List-Id: <news.example.net>\n' }],
      ['bounce', { bounce: true }, { headers: 'Return-Path: <>\n' }],
      ['auto-submitted', { autoSubmitted: 'auto-replied' }, { headers: 'Auto-Submitted: auto-replied\n' }],
      ['unattended', { unattended: true }, { from: `noreply-${randomBytes(3).toString('hex')}@example.net` }],
    ];
    for (const [label, flags, input] of cases) {
      const { message, thread } = await hmacTo(request, mail('plain.eml', input));
      for (const [name, value] of Object.entries(flags)) expect(message.attributes[name], `${label}: ${name}`).toBe(value);
      expect(thread.attributes.needsReply, label).toBe(false);
      expect(thread.attributes.status, label).toBe('open');
    }
    const plain = await hmacTo(request, mail('plain.eml', { headers: 'Auto-Submitted: no\n' }));
    expect(plain.thread.attributes.needsReply, 'Auto-Submitted: no needs a reply').toBe(true);
  });

  test('the stored html keeps no script, style, event attribute or javascript: link', async ({ request }) => {
    const { message } = await hmacTo(request, mail('html.eml'));
    const html = String(message.attributes.bodyHtml);
    expect(html).toContain('reader');
    for (const forbidden of ['<script', 'steal()', '<style', 'color: red', 'javascript:', '<iframe', 'a comment', '<head', '<!--']) {
      expect(html.toLowerCase(), `${forbidden} in ${html}`).not.toContain(forbidden.toLowerCase());
    }
    expect(html, 'no style, class, id or event attribute').not.toMatch(/\s(style|class|id|on[a-z]+)=/i);
    expect(html).toContain('href="https://example.com/ok"');
    expect(html).toContain('rel="noopener noreferrer nofollow"');
    expect(html).toContain('target="_blank"');
    expect(message.attributes.htmlDropped).toBe(false);
  });

  test('remote images are parked as data-kn-remote-src and counted; cid images are mapped', async ({ request }) => {
    const { message } = await hmacTo(request, mail('html.eml'));
    const html = String(message.attributes.bodyHtml);
    expect(html).toContain('data-kn-remote-src="https://tracker.example.com/pixel.png"');
    expect(html).toContain('data-kn-remote-src="http://tracker.example.com/second.png"');
    expect(html).toContain('data-kn-blocked="1"');
    expect(html).not.toMatch(/\ssrc="https?:/);
    expect(message.attributes.blockedImages).toBe(2);
    expect(html).toContain('data-kn-cid="logo@example.net"');
  });

  test('html-only mail gets its text from the sanitized html', async ({ request }) => {
    const { message } = await hmacTo(request, mail('html-only.eml'));
    const text = String(message.attributes.bodyText);
    expect(text).toContain('Hello world from the html');
    expect(text).toContain('second paragraph');
    expect(text).not.toContain('notText');
    expect(text).not.toContain('<');
    expect(String(message.attributes.snippet)).toContain('Hello world');
  });

  // -------------------------------------------------------------------------------------------
  // R18–R20, C15, C16: threading
  // -------------------------------------------------------------------------------------------

  test('a reply token in a recipient joins its thread', async ({ request }) => {
    const domain = `reply-${randomBytes(3).toString('hex')}.example.com`;
    const mailbox = await hmacMailbox(request, { replyDomain: domain });
    const first = await hmacTo(request, mail('plain.eml', { subject: 'Token origin' }), mailbox);
    const address = replyAddress('support', domain, replySecret, tenantAId, first.thread.id);
    const reply = await hmacTo(request, mail('plain.eml', { to: address, subject: 'Unrelated subject', from: freshAddress('replier') }), mailbox);
    expect(reply.thread.id).toBe(first.thread.id);
    expect(reply.thread.attributes.messageCount).toBe(2);
    // In Cc, upper case, with a display name: the same.
    const cased = `Support <${address.toUpperCase()}>`;
    const viaCc = await hmacTo(request, mail('plain.eml', { headers: `Cc: ${cased}\n`, subject: 'Another subject', from: freshAddress('cc') }), mailbox);
    expect(viaCc.thread.id).toBe(first.thread.id);
  });

  test("a token with a wrong tag, or of another mailbox's thread, falls through to the other rules", async ({ request }) => {
    const domain = `reply-${randomBytes(3).toString('hex')}.example.com`;
    const mailbox = await hmacMailbox(request, { replyDomain: domain });
    const other = await hmacMailbox(request, { replyDomain: domain });
    const own = await hmacTo(request, mail('plain.eml', { subject: 'Own thread' }), mailbox);
    const theirs = await hmacTo(request, mail('plain.eml', { subject: 'Their thread' }), other);
    const valid = replyAddress('support', domain, replySecret, tenantAId, own.thread.id);
    const flipped = `${valid.slice(0, valid.indexOf('@') - 1)}${valid[valid.indexOf('@') - 1] === '0' ? '1' : '0'}${valid.slice(valid.indexOf('@'))}`;
    const forged = replyAddress('support', domain, signingKey(), tenantAId, own.thread.id);
    const elsewhere = replyAddress('support', domain, replySecret, tenantAId, theirs.thread.id);
    const otherDomain = replyAddress('support', 'elsewhere.example.com', replySecret, tenantAId, own.thread.id);
    for (const to of [flipped, forged, elsewhere, otherDomain]) {
      const { thread, event } = await hmacTo(request, mail('plain.eml', { to, subject: `Fall through ${randomBytes(3).toString('hex')}` }), mailbox);
      expect(event.attributes.status, `${to} is no refusal`).toBe('routed');
      expect([own.thread.id, theirs.thread.id], to).not.toContain(thread.id);
      expect(relatedId(thread, 'mailbox')).toBe(mailbox.id);
    }
    // Falling through, the other rules still apply: In-Reply-To joins.
    const joined = await hmacTo(
      request,
      mail('plain.eml', { to: flipped, subject: 'Still a reply', headers: `In-Reply-To: <${own.message.attributes.messageId}>\n` }),
      mailbox,
    );
    expect(joined.thread.id).toBe(own.thread.id);
  });

  test('In-Reply-To, then References newest first, join the thread', async ({ request }) => {
    const mailbox = await hmacMailbox(request);
    const a = await hmacTo(request, mail('plain.eml', { subject: 'Thread A' }), mailbox);
    const b = await hmacTo(request, mail('plain.eml', { subject: 'Thread B' }), mailbox);
    const idA = String(a.message.attributes.messageId);
    const idB = String(b.message.attributes.messageId);
    const byReply = await hmacTo(request, mail('plain.eml', { subject: 'x1', headers: `In-Reply-To: <${idA}>\nReferences: <${idB}>\n` }), mailbox);
    expect(byReply.thread.id, 'In-Reply-To before References').toBe(a.thread.id);
    const byReferences = await hmacTo(request, mail('plain.eml', { subject: 'x2', headers: `References: <${idA}> <${idB}>\n` }), mailbox);
    expect(byReferences.thread.id, 'the newest reference').toBe(b.thread.id);
    const unknownFirst = await hmacTo(request, mail('plain.eml', { subject: 'x3', headers: `In-Reply-To: <${freshMessageId()}>\nReferences: <${idA}> <${freshMessageId()}>\n` }), mailbox);
    expect(unknownFirst.thread.id, 'unknown ids are skipped').toBe(a.thread.id);
  });

  test('the same normalized subject from the same requester within the window joins; another requester does not', async ({ request }) => {
    const mailbox = await hmacMailbox(request);
    const from = freshAddress('requester');
    const subject = `Order ${randomBytes(3).toString('hex')} is late`;
    const first = await hmacTo(request, mail('plain.eml', { from, subject }), mailbox);
    const reply = await hmacTo(request, mail('plain.eml', { from: from.toUpperCase(), subject: `RE: Fwd:  ${subject.toUpperCase()}` }), mailbox);
    expect(reply.thread.id).toBe(first.thread.id);
    expect(first.thread.attributes.normalizedSubject).toBe(subject.toLowerCase());
    const stranger = await hmacTo(request, mail('plain.eml', { from: freshAddress('stranger'), subject: `Re: ${subject}` }), mailbox);
    expect(stranger.thread.id).not.toBe(first.thread.id);
  });

  test('subjectThreadingDays 0 turns the subject rule off', async ({ request }) => {
    const mailbox = await hmacMailbox(request, { subjectThreadingDays: 0 });
    const from = freshAddress('requester');
    const subject = `No join ${randomBytes(3).toString('hex')}`;
    const first = await hmacTo(request, mail('plain.eml', { from, subject }), mailbox);
    const again = await hmacTo(request, mail('plain.eml', { from, subject: `Re: ${subject}` }), mailbox);
    expect(again.thread.id).not.toBe(first.thread.id);
  });

  test('a reply to a resolved thread opens a new thread whose parent is the old one', async ({ request }) => {
    // The closed thread is `spam`, not `resolved`: threads are written by the module only (C4, the
    // mailboxes spec's "no caller but the module writes" case), and slice 05 never resolves one
    // (slice 06's console does). `spam` is a closed status too (C16), set by SES's spam verdict (R21).
    const from = freshAddress('closed');
    const subject = `Closed ${randomBytes(3).toString('hex')}`;
    const closed = await sesMail(request, mail('plain.eml', { from, subject }), { verdicts: { ...{ spf: 'PASS', dkim: 'PASS', dmarc: 'PASS', virus: 'PASS' }, spam: 'FAIL' } });
    expect(closed.thread.attributes.status).toBe('spam');
    const reply = await sesMail(request, mail('plain.eml', { from, subject: `Re: ${subject}`, headers: `In-Reply-To: <${closed.message.attributes.messageId}>\n` }));
    expect(reply.thread.id).not.toBe(closed.thread.id);
    expect(relatedId(reply.thread, 'parent')).toBe(closed.thread.id);
    expect(reply.thread.attributes.status).toBe('open');
    expect((await record(request, THREADS, closed.thread.id)).attributes.status, 'the closed thread stays closed').toBe('spam');
    const bySubject = await sesMail(request, mail('plain.eml', { from, subject: `Re: ${subject}` }));
    expect(bySubject.thread.id, 'the subject rule never matches a closed thread').not.toBe(closed.thread.id);
  });

  // -------------------------------------------------------------------------------------------
  // R21–R23, C9, C10, C14: verdicts and attachments
  // -------------------------------------------------------------------------------------------

  test('a virus FAIL stores no attachment and marks the thread spam', async ({ request }) => {
    const { event, message, thread } = await sesMail(request, mail('with-attachment.eml'), { verdicts: { spf: 'PASS', dkim: 'PASS', dmarc: 'PASS', spam: 'PASS', virus: 'FAIL' } });
    expect(message.attributes.virus).toBe('FAIL');
    expect(thread.attributes.status).toBe('spam');
    expect(await attachmentsOf(request, MESSAGES, message.id)).toEqual([]);
    expect((await attachmentsOf(request, EVENTS, event.id)).length, 'the raw copy is still stored').toBe(1);
  });

  test('a spam FAIL marks the thread spam; an SPF FAIL alone does not', async ({ request }) => {
    const spam = await sesMail(request, mail('plain.eml'), { verdicts: { spf: 'PASS', dkim: 'PASS', dmarc: 'PASS', spam: 'FAIL', virus: 'PASS' } });
    expect(spam.thread.attributes.status).toBe('spam');
    const spf = await sesMail(request, mail('plain.eml'), { verdicts: { spf: 'FAIL', dkim: 'PASS', dmarc: 'PASS', spam: 'PASS', virus: 'PASS' } });
    expect(spf.event.attributes.status).toBe('routed');
    expect(spf.thread.attributes.status).toBe('open');
    expect(spf.message.attributes.spf).toBe('FAIL');
  });

  test('ses verdicts are stored; an hmac mail has none, whatever its headers say', async ({ request }) => {
    const verdicts: Verdicts = { spf: 'PASS', dkim: 'GRAY', dmarc: 'PASS', spam: 'PROCESSING_FAILED', virus: 'DISABLED', dmarcPolicy: 'quarantine' };
    const { message } = await sesMail(request, mail('plain.eml'), { verdicts });
    expect(message.attributes).toMatchObject({ spf: 'PASS', dkim: 'GRAY', dmarc: 'PASS', spam: 'PROCESSING_FAILED', virus: 'DISABLED', dmarcPolicy: 'quarantine' });
    const unknown = await sesMail(request, mail('plain.eml'), { verdicts: { spf: 'MAYBE', dkim: 'PASS' } });
    expect(unknown.message.attributes.spf ?? null, 'an unknown value is not kept').toBeNull();
    const headers = [
      'X-SES-Spam-Verdict: FAIL',
      'X-SES-Virus-Verdict: FAIL',
      'Received-SPF: fail (example.net: domain does not designate)',
      'Authentication-Results: amazonses.com; spf=fail; dkim=fail; dmarc=fail',
      '',
    ].join('\n');
    const { message: posted, thread } = await hmacTo(request, mail('with-attachment.eml', { headers }));
    for (const name of ['spf', 'dkim', 'dmarc', 'spam', 'virus', 'dmarcPolicy']) expect(posted.attributes[name] ?? null, name).toBeNull();
    expect(thread.attributes.status).toBe('open');
    expect((await attachmentsOf(request, MESSAGES, posted.id)).length).toBe(1);
  });

  test("an attachment's contentType is sniffed and declaredType kept", async ({ request }) => {
    const { message } = await hmacTo(request, mail('with-attachment.eml'));
    const parts = await attachmentsOf(request, MESSAGES, message.id);
    expect(parts.length, JSON.stringify(parts)).toBe(1);
    expect(parts[0].attributes.name).toBe('photo.jpg');
    expect(parts[0].attributes.declaredType).toBe('image/jpeg');
    expect(parts[0].attributes.contentType).toBe('image/png');
    expect(parts[0].attributes.status).toBe('STORED');
  });

  test('the raw copy is an attachment of the event, readable by admins and not by agents', async ({ request }) => {
    const body = mail('with-attachment.eml');
    const { event, message } = await hmacTo(request, body);
    const copies = await attachmentsOf(request, EVENTS, event.id);
    expect(copies.map((part) => part.attributes.name)).toEqual(['message.eml']);
    expect(copies[0].attributes.size).toBe(body.length);
    const link = await call(request, admin, 'POST', `/modules/kn-files/attachments/${copies[0].id}/download-links`);
    expect(link.status, show(link)).toBe(201);
    const refused = await attachmentsAnswer(request, agent.client, EVENTS, event.id);
    expect([403, 404], show(refused)).toContain(refused.status);
    const refusedLink = await call(request, agent.client, 'POST', `/modules/kn-files/attachments/${copies[0].id}/download-links`);
    expect([403, 404], show(refusedLink)).toContain(refusedLink.status);
    expect((await attachmentsOf(request, MESSAGES, message.id, agent.client)).length, "the agent reads the message's parts").toBe(1);
  });

  // -------------------------------------------------------------------------------------------
  // R24, C21: who reads mail
  // -------------------------------------------------------------------------------------------

  test('an agent reads threads and messages; a user without the grant gets 403 for the threads', async ({ request }) => {
    const { thread, message, event } = await hmacTo(request, mail('plain.eml'));
    expect((await record(request, THREADS, thread.id, agent.client)).id).toBe(thread.id);
    expect((await record(request, MESSAGES, message.id, agent.client)).id).toBe(message.id);
    expect((await messagesOf(request, thread.id, agent.client)).map((row) => row.id)).toContain(message.id);
    const events = await call(request, agent.client, 'GET', `/api/${EVENTS}/${event.id}`);
    expect(events.status, `an agent does not read the ledger: ${show(events)}`).not.toBe(200);
    // R24: without the collection's read grant the platform answers 403 FORBIDDEN.
    for (const [collection, id] of [
      [THREADS, thread.id],
      [MAILBOXES, hmac.id],
    ] as const) {
      expectError(await call(request, outsider.client, 'GET', `/api/${collection}/${id}`), 403, 'FORBIDDEN');
    }
  });

  // -------------------------------------------------------------------------------------------
  // C19: the redrive job (last: its deliveries were posted in beforeAll)
  // -------------------------------------------------------------------------------------------

  /** Waits until the redrive deliveries are idle for the job's two minutes, then runs it. */
  async function redriveNow(request: APIRequestContext): Promise<void> {
    const wait = redrive.postedAt + 125_000 - Date.now();
    if (wait > 0) await new Promise((resolve) => setTimeout(resolve, wait));
    await runRedrive(request);
  }

  async function redriveEvent(request: APIRequestContext, key: string): Promise<Resource> {
    const mailbox = redrive.mailbox as Resource;
    const found = await until(
      async () => (await eventsOf(request, mailbox.id)).find((event) => event.attributes.sourceKey === key) ?? null,
      (event) => event !== null && event.attributes.status !== 'received',
      60_000,
    );
    expect(found, `the event of ${key}`).not.toBeNull();
    return found as Resource;
  }

  test('ses: an S3 object that is missing is failed source-missing by the redrive job', async ({ request }) => {
    test.skip(minioUrl === null || redrive.mailbox === null, 'needs MINIO_URL: the Phase 6 test overlay MinIO (spec p6/05 C27)');
    test.setTimeout(300_000);
    const mailbox = redrive.mailbox as Resource;
    const waiting = (await eventsOf(request, mailbox.id)).find((event) => event.attributes.sourceKey === redrive.missing);
    expect(waiting, 'the delivery was recorded').toBeDefined();
    await redriveNow(request);
    const event = await redriveEvent(request, redrive.missing);
    expect(event.attributes.status, JSON.stringify(event.attributes)).toBe('failed');
    expect(event.attributes.reason).toBe('source-missing');
  });

  test('a delivery left received is finished by the redrive job', async ({ request }) => {
    test.skip(minioUrl === null || redrive.mailbox === null, 'needs MINIO_URL: the Phase 6 test overlay MinIO (spec p6/05 C27)');
    test.setTimeout(300_000);
    await redriveNow(request);
    const event = await redriveEvent(request, redrive.stored);
    expect(event.attributes.status, JSON.stringify(event.attributes)).toBe('routed');
    const message = await routedMessage(request, event);
    expect((await threadOf(request, message)).attributes.subject).toBe('Redriven mail');
    const read = await call(request, admin, 'GET', `/api/${EVENTS}/${event.id}`);
    expect(resourceOf(read).attributes.attempts, 'the forbidden attempt did not count').toBe(1);
  });
});
