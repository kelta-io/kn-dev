/**
 * The SNS fixture for spec p5/13's SES feedback cases (Annex B). Not a test file.
 *
 * It plays Amazon SNS: it signs SNS messages (SignatureVersion 1 or 2) with a test-only RSA key, and
 * an HTTPS server it runs in the Playwright worker serves that key's certificate (the
 * `SigningCertURL`) and the `SubscribeURL` of a subscription confirmation, counting every request,
 * so a case can tell whether kn-notify fetched a URL. No case reaches the internet.
 *
 * The stack reaches the server as `https://<SNS_FIXTURE_HOST>:<SNS_FIXTURE_PORT>`. The TLS
 * certificate is issued for that one name by the test-only CA in `support/certs/` (spec p5/13 Annex
 * B: the implementer's `gen-certs.sh` writes the files, and the Phase 5 test overlays add the CA to
 * the stack's test CA bundle). The same CA issues the signing certificate (`sns-signing.test-only.pem`)
 * with the fixture's name as its subject, since kn-notify accepts only a signing certificate that
 * chains to a trusted root and names a listed subject (spec p5/13 C17). The stack's platform
 * settings name the host: spec p5/13 Annex B has `acceptance/gate/fixtures.sh` (and
 * `scripts/stack-origin.sh`) at `KN_PHASE=5` add `<host>:<port>` to `notify.feedback.ses.cert-hosts`
 * and to `net.egress.allowed-hosts`, and `<host>` to `notify.feedback.ses.cert-subjects`.
 *
 * Environment:
 *   SNS_FIXTURE_HOST   optional. The name the stack reaches the server by (default "sns-fixture").
 *   SNS_FIXTURE_PORT   optional. Its port (default 8444).
 *   SNS_FIXTURE_BIND   optional. The address the server binds (default "0.0.0.0").
 *   SNS_FIXTURE_CERTS  optional. The directory of the four certificate files (default ./certs).
 */
import { createSign, randomUUID } from 'node:crypto';
import { readFileSync } from 'node:fs';
import { createServer, type Server } from 'node:https';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

import { optional } from './api';

const HOST = optional('SNS_FIXTURE_HOST') ?? 'sns-fixture';
const PORT = Number(optional('SNS_FIXTURE_PORT') ?? '8444');
const BIND = optional('SNS_FIXTURE_BIND') ?? '0.0.0.0';
const CERTS = optional('SNS_FIXTURE_CERTS') ?? path.join(path.dirname(fileURLToPath(import.meta.url)), 'certs');

/** The fixture's origin as the stack sees it. */
export const SNS_ORIGIN = `https://${HOST}:${PORT}`;
/** The fixture's signing certificate URL. Any `/SimpleNotificationService-<name>.pem` path serves the same certificate. */
export const CERT_URL = `${SNS_ORIGIN}/SimpleNotificationService-acceptance.pem`;

/** A certificate URL on the fixture no other case uses, so a case can count its fetches. */
export function freshCertUrl(): string {
  return `${SNS_ORIGIN}/SimpleNotificationService-${randomUUID().slice(0, 8)}.pem`;
}
/** A certificate URL on a host the setting does not list (nothing listens there). */
export const FOREIGN_CERT_URL = 'https://certs.example.com/SimpleNotificationService-acceptance.pem';

function certFile(name: string): string {
  return readFileSync(path.join(CERTS, name), 'utf-8');
}

export interface SnsFixture {
  /** How many requests reached `pathname` since the fixture started. */
  hits(pathname: string): number;
  close(): Promise<void>;
}

/** Starts the HTTPS server; call once per worker (`beforeAll`) and close it (`afterAll`). */
export async function startSnsFixture(): Promise<SnsFixture> {
  const signingCert = certFile('sns-signing.test-only.pem');
  const counts = new Map<string, number>();
  const server: Server = createServer(
    { cert: certFile('sns-fixture.test-only.pem'), key: certFile('sns-fixture-key.test-only.pem') },
    (req, res) => {
      const pathname = new URL(req.url ?? '/', SNS_ORIGIN).pathname;
      counts.set(pathname, (counts.get(pathname) ?? 0) + 1);
      if (req.method === 'GET' && /^\/SimpleNotificationService-[A-Za-z0-9-]+\.pem$/.test(pathname)) {
        res.writeHead(200, { 'Content-Type': 'application/x-pem-file' });
        res.end(signingCert);
        return;
      }
      if (req.method === 'GET' && pathname.startsWith('/confirm/')) {
        res.writeHead(200, { 'Content-Type': 'text/xml' });
        res.end('<ConfirmSubscriptionResponse/>');
        return;
      }
      res.writeHead(404);
      res.end();
    },
  );
  await new Promise<void>((resolve, reject) => {
    server.once('error', reject);
    server.listen(PORT, BIND, () => resolve());
  });
  return {
    hits: (pathname) => counts.get(pathname) ?? 0,
    close: () => new Promise<void>((resolve) => server.close(() => resolve())),
  };
}

/** A topic ARN no other case uses (a fixed test account and region). */
export function freshTopicArn(): string {
  return `arn:aws:sns:eu-west-1:000000000000:acc-p513-${randomUUID().slice(0, 8)}`;
}

export type SnsType = 'Notification' | 'SubscriptionConfirmation' | 'UnsubscribeConfirmation';

export interface SnsInput {
  readonly type: SnsType;
  readonly topicArn: string;
  /** The `Message` string: for a notification, the SES event's JSON. */
  readonly message: string;
  readonly signatureVersion?: '1' | '2';
  readonly signingCertUrl?: string;
  /** ISO 8601; default now. */
  readonly timestamp?: string;
  readonly subject?: string;
  /** The confirmation's path on the fixture (`/confirm/<id>`); default a fresh one. */
  readonly subscribePath?: string;
  /**
   * The `TopicArn` query parameter of the fixture's `SubscribeURL` (spec p5/13 C18); default the
   * envelope's own `topicArn`, as SNS sends it.
   */
  readonly subscribeTopicArn?: string;
  /** A whole `SubscribeURL` instead of one on the fixture. */
  readonly subscribeUrl?: string;
}

/** The SNS fields signed for `type`, in AWS's order (spec p5/13 C17). */
function signedFields(type: SnsType, envelope: Record<string, string>): string[] {
  return type === 'Notification'
    ? ['Message', 'MessageId', ...(envelope.Subject === undefined ? [] : ['Subject']), 'Timestamp', 'TopicArn', 'Type']
    : ['Message', 'MessageId', 'SubscribeURL', 'Timestamp', 'Token', 'TopicArn', 'Type'];
}

/** A signed SNS envelope, as the JSON body SNS posts. */
export function snsMessage(input: SnsInput): Record<string, string> {
  const version = input.signatureVersion ?? '2';
  const envelope: Record<string, string> = {
    Type: input.type,
    MessageId: randomUUID(),
    TopicArn: input.topicArn,
    Message: input.message,
    Timestamp: input.timestamp ?? new Date().toISOString(),
    SignatureVersion: version,
    SigningCertURL: input.signingCertUrl ?? CERT_URL,
  };
  if (input.subject !== undefined) envelope.Subject = input.subject;
  if (input.type !== 'Notification') {
    envelope.Token = randomUUID().replace(/-/g, '');
    // SNS's real shape: `?Action=ConfirmSubscription&TopicArn=…&Token=…` (spec p5/13 C18).
    const query = new URLSearchParams({
      Action: 'ConfirmSubscription',
      TopicArn: input.subscribeTopicArn ?? input.topicArn,
      Token: envelope.Token,
    });
    envelope.SubscribeURL =
      input.subscribeUrl ?? `${SNS_ORIGIN}${input.subscribePath ?? `/confirm/${randomUUID()}`}?${query.toString()}`;
  }
  const canonical = signedFields(input.type, envelope)
    .map((field) => `${field}\n${envelope[field]}\n`)
    .join('');
  const signer = createSign(version === '2' ? 'RSA-SHA256' : 'RSA-SHA1');
  signer.update(canonical, 'utf-8');
  envelope.Signature = signer.sign(certFile('sns-signing-key.test-only.pem'), 'base64');
  return envelope;
}

/** `envelope` with one bit of its signature flipped. */
export function badSignature(envelope: Record<string, string>): Record<string, string> {
  const bytes = Buffer.from(envelope.Signature, 'base64');
  bytes[bytes.length - 1] ^= 0x01;
  return { ...envelope, Signature: bytes.toString('base64') };
}

/** The headers SNS posts with: its message type and a JSON body sent as text/plain. */
export function snsHeaders(envelope: Record<string, string>): Record<string, string> {
  return {
    'Content-Type': 'text/plain; charset=UTF-8',
    'x-amz-sns-message-type': envelope.Type,
    'x-amz-sns-message-id': envelope.MessageId,
    'x-amz-sns-topic-arn': envelope.TopicArn,
  };
}

/** An SES bounce event (identity notification shape: `notificationType`). */
export function bounce(recipients: readonly string[], bounceType: 'Permanent' | 'Transient' | 'Undetermined' = 'Permanent'): string {
  return JSON.stringify({
    notificationType: 'Bounce',
    bounce: {
      bounceType,
      bounceSubType: bounceType === 'Permanent' ? 'General' : 'MailboxFull',
      bouncedRecipients: recipients.map((emailAddress) => ({ emailAddress, status: '5.1.1', action: 'failed' })),
      timestamp: new Date().toISOString(),
      feedbackId: randomUUID(),
    },
    mail: { source: 'sender@example.com', messageId: randomUUID(), destination: [...recipients] },
  });
}

/** An SES complaint event; `feedbackType` `not-spam` is a retraction. */
export function complaint(recipients: readonly string[], feedbackType = 'abuse'): string {
  return JSON.stringify({
    notificationType: 'Complaint',
    complaint: {
      complainedRecipients: recipients.map((emailAddress) => ({ emailAddress })),
      complaintFeedbackType: feedbackType,
      timestamp: new Date().toISOString(),
      feedbackId: randomUUID(),
    },
    mail: { source: 'sender@example.com', messageId: randomUUID(), destination: [...recipients] },
  });
}

/** An SES delivery event: carries nothing to suppress. */
export function delivery(recipients: readonly string[]): string {
  return JSON.stringify({
    notificationType: 'Delivery',
    delivery: { recipients: [...recipients], timestamp: new Date().toISOString() },
    mail: { source: 'sender@example.com', messageId: randomUUID(), destination: [...recipients] },
  });
}

/** `event` (one of the above) in the configuration-set event-publishing shape: `eventType`. */
export function asEventPublishing(event: string): string {
  const parsed = JSON.parse(event) as Record<string, unknown>;
  const { notificationType, ...rest } = parsed;
  return JSON.stringify({ eventType: notificationType, ...rest });
}
