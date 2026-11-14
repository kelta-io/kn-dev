// Spec p5/13: SES bounce and complaint feedback through Amazon SNS, played by the SNS fixture
// (support/sns-fixture.ts). Kelta Next only; every case skips until the stack has built p5/13.
import { expect, test, type APIRequestContext } from '@playwright/test';

import { admin, clearTenantValue, need, raw, setTenantValue, tenantB, type Client } from '../support/api';
import {
  addSuppression,
  clearSuppressions,
  createTemplate,
  deleteTemplate,
  freshRecipient,
  messageIn,
  send,
  suppressionsOf,
  waitForMail,
  waitForSuppression,
} from '../support/mail';
import {
  asEventPublishing,
  badSignature,
  bounce,
  complaint,
  delivery,
  FOREIGN_CERT_URL,
  freshCertUrl,
  freshTopicArn,
  snsHeaders,
  snsMessage,
  startSnsFixture,
  type SnsFixture,
} from '../support/sns-fixture';
import { forSlice } from '../support/slices';

const TOPICS = 'notify.feedback.ses.topic-arns';

/** POSTs `envelope` to `client`'s feedback route as SNS does. */
function deliver(request: APIRequestContext, envelope: Record<string, string>, client: Client = admin) {
  return raw(request, 'POST', '/notify/ses-feedback', {
    base: client.base,
    headers: snsHeaders(envelope),
    body: JSON.stringify(envelope),
  });
}

test.describe('P5.13 SES feedback', forSlice('p5/13'), () => {
  let fixture: SnsFixture;
  const topic = freshTopicArn();
  let news: { key: string; id: string };
  let receipt: { key: string; id: string };

  test.beforeAll(async ({ request }) => {
    fixture = await startSnsFixture();
    await setTenantValue(request, admin, TOPICS, [topic]);
    news = await createTemplate(request, admin, false);
    receipt = await createTemplate(request, admin, true);
  });

  test.afterAll(async ({ request }) => {
    await clearTenantValue(request, admin, TOPICS);
    if (news !== undefined) await deleteTemplate(request, admin, news.id);
    if (receipt !== undefined) await deleteTemplate(request, admin, receipt.id);
    if (fixture !== undefined) await fixture.close();
  });

  const notification = (message: string, extra: Partial<Parameters<typeof snsMessage>[0]> = {}) =>
    snsMessage({ type: 'Notification', topicArn: topic, message, ...extra });

  test('a permanent bounce from a listed topic suppresses every bounced recipient as BOUNCE', async ({ request }) => {
    const first = freshRecipient();
    const second = freshRecipient();
    const [local, domain] = second.split('@');
    const answer = await deliver(request, notification(bounce([first, `${local.toUpperCase()}@${domain}`])));
    expect(answer.status, answer.text).toBe(200);
    for (const address of [first, second]) {
      const row = await waitForSuppression(request, admin, address);
      expect(row.attributes.address).toBe(address);
      expect(row.attributes.reason).toBe('BOUNCE');
      expect(typeof row.attributes.feedbackId).toBe('string');
      await clearSuppressions(request, admin, address);
    }
  });

  test('a bounced address gets no mail at all, transactional mail included', async ({ request }) => {
    const to = freshRecipient();
    expect((await deliver(request, notification(bounce([to])))).status).toBe(200);
    await waitForSuppression(request, admin, to);
    for (const key of [news.key, receipt.key]) {
      const sent = await send(request, admin, to, key);
      expect(sent.attributes.status).toBe('SUPPRESSED');
      expect(sent.attributes.suppressionReason).toBe('BOUNCE');
    }
    await clearSuppressions(request, admin, to);
  });

  test('a complaint suppresses the address as COMPLAINT, for non-transactional mail only', async ({ request }) => {
    const to = freshRecipient();
    expect((await deliver(request, notification(complaint([to])))).status).toBe(200);
    const row = await waitForSuppression(request, admin, to);
    expect(row.attributes.reason).toBe('COMPLAINT');
    expect((await send(request, admin, to, news.key)).attributes.status).toBe('SUPPRESSED');
    const transactional = await send(request, admin, to, receipt.key);
    expect(transactional.attributes.status).toBe('QUEUED');
    await messageIn(request, admin, transactional.id, ['SENT']);
    await waitForMail(request, to);
    await clearSuppressions(request, admin, to);
  });

  test('a not-spam complaint, a transient bounce and a delivery answer 200 and suppress nothing', async ({ request }) => {
    const to = freshRecipient();
    for (const message of [complaint([to], 'not-spam'), bounce([to], 'Transient'), bounce([to], 'Undetermined'), delivery([to])]) {
      const answer = await deliver(request, notification(message));
      expect(answer.status, answer.text).toBe(200);
    }
    await new Promise((resolve) => setTimeout(resolve, 2000));
    expect(await suppressionsOf(request, admin, to)).toEqual([]);
  });

  test('the configuration-set event shape (eventType) is read like a notification', async ({ request }) => {
    const to = freshRecipient();
    expect((await deliver(request, notification(asEventPublishing(bounce([to]))))).status).toBe(200);
    expect((await waitForSuppression(request, admin, to)).attributes.reason).toBe('BOUNCE');
    await clearSuppressions(request, admin, to);
  });

  test('a replayed notification adds no record', async ({ request }) => {
    const to = freshRecipient();
    const envelope = notification(bounce([to]));
    expect((await deliver(request, envelope)).status).toBe(200);
    expect((await deliver(request, envelope)).status).toBe(200);
    await waitForSuppression(request, admin, to);
    expect(await suppressionsOf(request, admin, to)).toHaveLength(1);
    await clearSuppressions(request, admin, to);
  });

  test('a bounce of an address suppressed for another reason widens it to BOUNCE', async ({ request }) => {
    const to = freshRecipient();
    expect((await addSuppression(request, admin, to, 'UNSUBSCRIBE')).status).toBe(201);
    expect((await deliver(request, notification(bounce([to])))).status).toBe(200);
    await expect
      .poll(async () => (await suppressionsOf(request, admin, to)).map((row) => row.attributes.reason))
      .toEqual(['BOUNCE']);
    await clearSuppressions(request, admin, to);
  });

  test('a bad signature is 403 and writes nothing', async ({ request }) => {
    const to = freshRecipient();
    const answer = await deliver(request, badSignature(notification(bounce([to]))));
    expect(answer.status).toBe(403);
    expect(answer.text).toBe('');
    expect(await suppressionsOf(request, admin, to)).toEqual([]);
  });

  test('a topic the tenant does not list is 403, and its certificate is never fetched', async ({ request }) => {
    const to = freshRecipient();
    const certUrl = freshCertUrl();
    const answer = await deliver(request, snsMessage({ type: 'Notification', topicArn: freshTopicArn(), message: bounce([to]), signingCertUrl: certUrl }));
    expect(answer.status).toBe(403);
    expect(fixture.hits(new URL(certUrl).pathname)).toBe(0);
    expect(await suppressionsOf(request, admin, to)).toEqual([]);
  });

  test('a certificate URL on an unlisted host, or over http, is 403 and never fetched', async ({ request }) => {
    const to = freshRecipient();
    const overHttp = freshCertUrl().replace(/^https:/, 'http:');
    for (const signingCertUrl of [FOREIGN_CERT_URL, overHttp]) {
      const answer = await deliver(request, notification(bounce([to]), { signingCertUrl }));
      expect(answer.status, signingCertUrl).toBe(403);
    }
    expect(fixture.hits(new URL(overHttp).pathname)).toBe(0);
    expect(await suppressionsOf(request, admin, to)).toEqual([]);
  });

  test('the certificate is fetched once and then cached', async ({ request }) => {
    const certUrl = freshCertUrl();
    for (let i = 0; i < 3; i += 1) {
      const to = freshRecipient();
      expect((await deliver(request, notification(delivery([to]), { signingCertUrl: certUrl }))).status).toBe(200);
    }
    // Each kn-notify replica caches the certificate (C17): at most one fetch per replica.
    expect(fixture.hits(new URL(certUrl).pathname)).toBeGreaterThanOrEqual(1);
    expect(fixture.hits(new URL(certUrl).pathname)).toBeLessThanOrEqual(2);
  });

  test('SignatureVersion 1 is 403 under the default minimum version 2', async ({ request }) => {
    const to = freshRecipient();
    const answer = await deliver(request, notification(bounce([to]), { signatureVersion: '1' }));
    expect(answer.status).toBe(403);
    expect(await suppressionsOf(request, admin, to)).toEqual([]);
  });

  test('a message older than the maximum age, or from the future, is 403', async ({ request }) => {
    const to = freshRecipient();
    const old = new Date(Date.now() - 2 * 86_400_000).toISOString();
    const future = new Date(Date.now() + 3_600_000).toISOString();
    for (const timestamp of [old, future]) {
      expect((await deliver(request, notification(bounce([to]), { timestamp }))).status, timestamp).toBe(403);
    }
    expect(await suppressionsOf(request, admin, to)).toEqual([]);
  });

  test('a body that is not an SNS message is 400', async ({ request }) => {
    for (const body of ['not json', '[]', JSON.stringify({ Type: 'Notification' }), JSON.stringify({ Type: 'Other', TopicArn: topic })]) {
      const answer = await raw(request, 'POST', '/notify/ses-feedback', { headers: { 'Content-Type': 'text/plain' }, body });
      expect(answer.status, body).toBe(400);
    }
  });

  test('a subscription confirmation from a listed topic is confirmed once', async ({ request }) => {
    const path = `/confirm/${freshTopicArn().split(':').pop()}`;
    const answer = await deliver(request, snsMessage({ type: 'SubscriptionConfirmation', topicArn: topic, message: 'confirm', subscribePath: path }));
    expect(answer.status, answer.text).toBe(200);
    expect(fixture.hits(path)).toBe(1);
  });

  test('a subscription confirmation from an unlisted topic is 403 and not confirmed', async ({ request }) => {
    const path = `/confirm/${freshTopicArn().split(':').pop()}`;
    const answer = await deliver(request, snsMessage({ type: 'SubscriptionConfirmation', topicArn: freshTopicArn(), message: 'confirm', subscribePath: path }));
    expect(answer.status).toBe(403);
    expect(fixture.hits(path)).toBe(0);
  });

  test('a SubscribeURL on a host the platform does not list is 403 and not fetched', async ({ request }) => {
    const answer = await deliver(
      request,
      snsMessage({ type: 'SubscriptionConfirmation', topicArn: topic, message: 'confirm', subscribeUrl: 'https://confirm.example.com/confirm/x' }),
    );
    expect(answer.status).toBe(403);
  });

  test("a SubscribeURL whose TopicArn is not the message's topic is 403 and not fetched", async ({ request }) => {
    const path = `/confirm/${freshTopicArn().split(':').pop()}`;
    const answer = await deliver(
      request,
      snsMessage({ type: 'SubscriptionConfirmation', topicArn: topic, message: 'confirm', subscribePath: path, subscribeTopicArn: freshTopicArn() }),
    );
    expect(answer.status).toBe(403);
    expect(fixture.hits(path)).toBe(0);
  });

  test('an unsubscribe confirmation answers 200 and is not acted on', async ({ request }) => {
    const path = `/confirm/${freshTopicArn().split(':').pop()}`;
    const answer = await deliver(request, snsMessage({ type: 'UnsubscribeConfirmation', topicArn: topic, message: 'bye', subscribePath: path }));
    expect(answer.status).toBe(200);
    expect(fixture.hits(path)).toBe(0);
  });

  test("tenant A's topic on tenant B's route is 403; B's own topic suppresses in B only", async ({ request }) => {
    const b = need(tenantB, 'needs TENANT_B_BASE_URL and TENANT_B_TOKEN');
    const to = freshRecipient();
    const topicB = freshTopicArn();
    // B lists a topic of its own first, so the 403 below comes from the tenant binding, not an empty list.
    await setTenantValue(request, b, TOPICS, [topicB]);
    try {
      expect((await deliver(request, notification(bounce([to])), b)).status).toBe(403);
      expect(await suppressionsOf(request, b, to)).toEqual([]);
      const answer = await deliver(request, snsMessage({ type: 'Notification', topicArn: topicB, message: bounce([to]) }), b);
      expect(answer.status, answer.text).toBe(200);
      await waitForSuppression(request, b, to);
      expect(await suppressionsOf(request, admin, to)).toEqual([]);
    } finally {
      await clearSuppressions(request, b, to);
      await clearTenantValue(request, b, TOPICS);
    }
  });

  test('the feedback route takes no credential: a bearer token is ignored, not checked', async ({ request }) => {
    const to = freshRecipient();
    const envelope = notification(bounce([to]));
    const answer = await raw(request, 'POST', '/notify/ses-feedback', {
      headers: { ...snsHeaders(envelope), Authorization: 'Bearer not-a-token' },
      body: JSON.stringify(envelope),
    });
    expect(answer.status, answer.text).toBe(200);
    await waitForSuppression(request, admin, to);
    await clearSuppressions(request, admin, to);
  });
});
