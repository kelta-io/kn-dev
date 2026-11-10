/**
 * Inbound webhooks (spec p3/14): Standard Webhooks secrets and signatures made in the test, and
 * deliveries to the receiver `POST <tenant base>/hooks/<flow>`.
 *
 * The receiver is outside `/api/**` and takes no bearer token: a delivery is authenticated by its
 * signature alone (spec C6, C8).
 */
import { createHmac, randomBytes, randomUUID } from 'node:crypto';

import type { APIRequestContext } from '@playwright/test';

import type { Client } from './api';
import { registerSecret } from './run-secrets';

/** The vault's credential type for webhook secrets (spec C2). */
export const WEBHOOK_SECRET_TYPE = 'webhook-secret';

/**
 * The receiver's default body cap (spec C7): `flows.webhook.max-body-bytes`, smaller than the run
 * state's room under `flows.run.max-state-bytes`.
 */
export const MAX_BODY_BYTES = 131072;

/** `flows.webhook.tolerance-seconds`'s default (spec C8). */
export const TOLERANCE_SECONDS = 300;

/**
 * A Standard Webhooks secret: `whsec_` and the base64 of 32 random bytes. The secret and its key
 * (the base64 alone) are registered with the run's secret inventory (./run-secrets.ts).
 */
export function newSecret(): string {
  const key = registerSecret(randomBytes(32).toString('base64'));
  return registerSecret(`whsec_${key}`);
}

/** A sender's delivery id. */
export function newDeliveryId(): string {
  return `msg_${randomUUID()}`;
}

/** A JSON object body of exactly `bytes` bytes. */
export function sizedBody(bytes: number): string {
  return JSON.stringify({ pad: 'x'.repeat(bytes - '{"pad":""}'.length) });
}

export function nowSeconds(): number {
  return Math.floor(Date.now() / 1000);
}

/** The `v1,<base64>` signature of `<id>.<timestamp>.<body>` under `secret`. */
export function signature(secret: string, id: string, timestamp: number, body: string): string {
  const key = Buffer.from(secret.slice('whsec_'.length), 'base64');
  return `v1,${createHmac('sha256', key).update(`${id}.${timestamp}.${body}`).digest('base64')}`;
}

export interface Delivery {
  /** `webhook-id`; a new one when absent. */
  readonly id?: string;
  /** `webhook-timestamp` in seconds; now when absent. */
  readonly timestamp?: number;
  /** The raw body; `{}` when absent. */
  readonly body?: string;
  /** `Content-Type`; `application/json` when absent. */
  readonly contentType?: string;
  /** The whole `webhook-signature` value; signed with the secret when absent. */
  readonly signatureHeader?: string;
  /** Headers to drop from the request. */
  readonly without?: readonly string[];
  /** Headers to add to the request. */
  readonly extra?: Readonly<Record<string, string>>;
}

export interface HookResult {
  readonly id: string;
  readonly status: number;
  readonly text: string;
  readonly headers: Record<string, string>;
}

/** POSTs one delivery to `<client.base>/hooks/<flowName>`, signed with `secret` unless told otherwise. */
export async function deliver(
  request: APIRequestContext,
  client: Client,
  flowName: string,
  secret: string,
  delivery: Delivery = {},
): Promise<HookResult> {
  const id = delivery.id ?? newDeliveryId();
  const timestamp = delivery.timestamp ?? nowSeconds();
  const body = delivery.body ?? '{}';
  const headers: Record<string, string> = {
    'Content-Type': delivery.contentType ?? 'application/json',
    'webhook-id': id,
    'webhook-timestamp': String(timestamp),
    'webhook-signature': delivery.signatureHeader ?? signature(secret, id, timestamp, body),
  };
  for (const name of delivery.without ?? []) delete headers[name];
  Object.assign(headers, delivery.extra ?? {});
  const response = await request.fetch(`${client.base}/hooks/${encodeURIComponent(flowName)}`, {
    method: 'POST',
    headers,
    data: body,
    failOnStatusCode: false,
  });
  return { id, status: response.status(), text: await response.text(), headers: response.headers() };
}
