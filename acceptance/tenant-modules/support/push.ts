/**
 * Browser push for the tenant modules' cases (kn-dev spec p6/14): a portal app with its VAPID key,
 * a member's enrolled browser and the push service stand-in (compose/push-stand-in.yaml). A lean
 * copy of acceptance/api/support/web-push.ts, since a suite must not import another suite's
 * Playwright files. Not a test file.
 *
 * Environment, beyond ./portal-app.ts's:
 *   PUSH_STAND_IN_URL  required by the push cases. The stand-in's admin API as this runner reaches
 *                      it (http://localhost:8034; http://push-stand-in:8080 in the gate). A case
 *                      that cannot reach it fails: it is never skipped (spec p6/14, test map).
 */
import { generateKeyPairSync } from 'node:crypto';
import { expect, type APIRequestContext } from '@playwright/test';

import { admin, call, create, resourceOf, show, uniqueName, type Client } from './api';
import { portalApp, type PortalApp } from './portal-app';
import { registerSecret } from './run-secrets';

/** The app's HTTPS origin, which its VAPID key names. No server answers it. */
const ORIGIN = 'https://app.example.test';

export interface PushApp {
  readonly portal: PortalApp;
  readonly keyVersion: string;
  /** Deletes the key and the app; any outcome of the key's deletion is accepted. */
  readonly remove: (request: APIRequestContext) => Promise<void>;
}

/** A portal app of tenant A whose members can enroll browsers. */
export async function pushApp(request: APIRequestContext): Promise<PushApp> {
  const portal = await portalApp(request, `${ORIGIN}/callback`);
  const { d, x, y } = generateKeyPairSync('ec', { namedCurve: 'P-256' }).privateKey.export({ format: 'jwk' });
  const publicKey = Buffer.concat([Buffer.from([4]), Buffer.from(String(x), 'base64url'), Buffer.from(String(y), 'base64url')]).toString('base64url');
  const keyVersion = uniqueName('v').replace(/_/g, '-').toLowerCase().slice(0, 40);
  const key = await create(request, admin, '/api/credentials', 'credentials', {
    name: uniqueName('acc-p614').replace(/_/g, '-').toLowerCase(),
    credentialType: 'web-push-vapid',
    properties: { appId: portal.clientId, origin: ORIGIN, keyVersion, publicKey, contact: 'mailto:push@example.test', state: 'current' },
    secret: { privateKey: registerSecret(String(d)) },
  });
  if (key.status !== 201) await portal.remove(request);
  expect(key.status, `create the VAPID key: ${show(key)}`).toBe(201);
  const keyId = resourceOf(key).id;
  return {
    portal,
    keyVersion,
    remove: async (context) => {
      await call(context, admin, 'DELETE', `/api/credentials/${keyId}`);
      await portal.remove(context);
    },
  };
}

export interface Received {
  /** What the stand-in answered. */
  readonly status: number;
  /** The message the browser decrypted: `messageId`, `title`, `body`, `route`. */
  readonly payload: Record<string, unknown>;
}

export interface Browser {
  /** Every message its push service took for it, oldest first. */
  received(): Promise<Received[]>;
}

async function standIn(method: 'GET' | 'POST', path: string): Promise<unknown> {
  const base = (process.env.PUSH_STAND_IN_URL ?? '').trim().replace(/\/+$/, '');
  if (base === '') throw new Error('PUSH_STAND_IN_URL is required: the push service stand-in (see ../README.md)');
  const response = await fetch(`${base}/_admin${path}`, { method, signal: AbortSignal.timeout(10_000) });
  expect(response.ok, `the push stand-in: ${method} answered ${response.status}`).toBe(true);
  return response.json();
}

/** A new browser, enrolled for `member`, whose token must come from `app`. */
export async function enrolledBrowser(request: APIRequestContext, app: PushApp, member: Client): Promise<Browser> {
  const { id, subscription } = (await standIn('POST', '/subscriptions')) as { id: string; subscription: { endpoint: string; auth: string } };
  registerSecret(subscription.endpoint);
  registerSecret(subscription.auth);
  const made = await create(request, member, '/api/notify/push-devices', 'push-devices', {
    platform: 'web', appId: app.portal.clientId, keyVersion: app.keyVersion, locale: 'en-US', subscription,
  });
  expect(made.status, show(made)).toBe(201);
  return { received: async () => ((await standIn('GET', `/subscriptions/${id}`)) as { messages: Received[] }).messages };
}
