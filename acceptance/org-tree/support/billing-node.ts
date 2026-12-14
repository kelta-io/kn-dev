/**
 * P9.11 / P9.14 — kn-billing for the node-plan cases (kn-dev/specs/p9/14-gate.md C17). Not a test
 * file. Self-contained: it starts `acceptance/modules/support/module-fixture.mjs` (plain Node) and
 * imports no other suite's playwright file.
 *
 * Two ways in:
 *  - `KN_BILLING_URL` (kn-billing's own plain-HTTP address): the fixture proxies `/kn-billing` to
 *    it (spec p4/10 C35), the platform operator (PLATFORM_BASE_URL, PLATFORM_TOKEN) registers its
 *    manifest, and tenant A installs it with a fresh `stripe` credential, unless tenant A already
 *    has kn-billing. What this file installed, it removes again.
 *  - `KN_BILLING_INSTALLED=1`: kn-billing is already installed and enabled in tenant A.
 * Otherwise `billingSetup` answers why the cases skip.
 */
import { randomBytes } from 'node:crypto';

import { expect, type APIRequestContext } from '@playwright/test';

import { startModuleFixture, type ModuleFixture } from '../../modules/support/module-fixture.mjs';

import { admin, call, isRecord, platform, resourceOf, resourcesOf, sleep, type Client } from './org-tree';
import { registerSecret } from './run-secrets';

export const BILLING_ID = 'kn-billing';
const REGISTRY = '/api/admin/module-versions';

export const billingUrl: string | null = process.env.KN_BILLING_URL?.trim() || null;
export const billingInstalled = process.env.KN_BILLING_INSTALLED === '1';

export interface BillingSetup {
  /** Why the cases cannot run, or null. */
  readonly skip: string | null;
  readonly fixture: ModuleFixture | null;
  /** What this run installed, removed in `tearDownBilling`. */
  readonly installed: { installId: string; versionId: string; registered: boolean; credentialId: string } | null;
}

function show(result: { status: number; body: unknown }): string {
  return `${result.status} ${JSON.stringify(result.body)}`;
}

function relatedOf(data: unknown, name: string): string | null {
  if (!isRecord(data) || !isRecord(data.relationships)) return null;
  const rel = data.relationships[name];
  return isRecord(rel) && isRecord(rel.data) && typeof rel.data.id === 'string' ? rel.data.id : null;
}

/** Whether kn-billing is installed and enabled in tenant A. */
export async function billingActive(request: APIRequestContext): Promise<boolean> {
  const listed = await call(request, admin, 'GET', `/api/tenant-modules?filter%5BmoduleId%5D=${BILLING_ID}`);
  if (listed.status !== 200) return false;
  return resourcesOf(listed).some((row) => row.attributes.moduleId === BILLING_ID && row.attributes.enabled !== false && row.attributes.status === 'active');
}

async function installFrom(request: APIRequestContext, operator: Client, fixture: ModuleFixture): Promise<NonNullable<BillingSetup['installed']>> {
  const base = fixture.proxy(`/${BILLING_ID}`, billingUrl as string).replace(/\/$/, '');
  const url = `${base}/.well-known/kn-module.json`;
  const fetched = await call(request, operator, 'POST', REGISTRY, { data: { type: 'module-versions', attributes: { url } } });
  expect([200, 201], `register kn-billing: ${show(fetched)}`).toContain(fetched.status);
  const versionId = resourceOf(fetched).id;
  const registered = fetched.status === 201;
  const rel = { moduleVersion: { data: { type: 'module-versions', id: versionId } } };
  const plan = await call(request, admin, 'POST', '/api/tenant-module-plans', {
    data: { type: 'tenant-module-plans', attributes: { operation: 'install' }, relationships: rel },
  });
  expect(plan.status, show(plan)).toBe(200);
  // a new PORTAL or module-writable collection is an access step, and access steps are destructive
  const applied = await call(request, admin, 'POST', '/api/tenant-module-applies', {
    data: { type: 'tenant-module-applies', attributes: { operation: 'install', planDigest: resourceOf(plan).id, allowDestructive: true }, relationships: rel },
  });
  expect(applied.status, show(applied)).toBe(201);
  const installId = relatedOf(applied.body.data, 'tenantModule');
  expect(installId, show(applied)).not.toBeNull();
  const deadline = Date.now() + 120_000;
  for (;;) {
    const read = await call(request, admin, 'GET', `/api/tenant-modules/${installId}`);
    if (read.status === 200 && resourceOf(read).attributes.status === 'active') break;
    if (Date.now() > deadline) throw new Error(`kn-billing install ${installId} is not active: ${show(read)}`);
    await sleep(500);
  }
  const token = randomBytes(12).toString('hex');
  const credential = await call(request, admin, 'POST', '/api/credentials', {
    data: {
      type: 'credentials',
      attributes: {
        name: 'stripe',
        credentialType: 'kn-billing-stripe',
        description: 'Acceptance: the stripe-mock account',
        properties: {},
        secret: { secretKey: registerSecret(`sk_test_${token}`), webhookSecret: registerSecret(`whsec_${token}`) },
      },
    },
  });
  expect(credential.status, `kn-billing credential: ${credential.status}`).toBe(201);
  return { installId: installId as string, versionId, registered, credentialId: resourceOf(credential).id };
}

/** Prepares kn-billing in tenant A for the node-plan cases (C17). */
export async function setUpBilling(request: APIRequestContext): Promise<BillingSetup> {
  if (billingUrl === null) {
    return { skip: billingInstalled ? null : 'neither KN_BILLING_URL nor KN_BILLING_INSTALLED=1 is set: kn-billing is not in tenant A', fixture: null, installed: null };
  }
  const fixture = await startModuleFixture();
  try {
    if (await billingActive(request)) return { skip: null, fixture, installed: null };
    if (platform === null) {
      return { skip: 'KN_BILLING_URL needs PLATFORM_BASE_URL and PLATFORM_TOKEN: kn-billing is a registered version', fixture, installed: null };
    }
    return { skip: null, fixture, installed: await installFrom(request, platform, fixture) };
  } catch (error) {
    await fixture.close();
    throw error;
  }
}

/** Removes what `setUpBilling` installed and stops the fixture. */
export async function tearDownBilling(request: APIRequestContext, setup: BillingSetup | undefined): Promise<void> {
  if (setup === undefined) return;
  try {
    const installed = setup.installed;
    if (installed !== null) {
      // the credential first: while one of billing's type exists, the uninstall plan is blocked
      await call(request, admin, 'DELETE', `/api/credentials/${installed.credentialId}`);
      const rel = { tenantModule: { data: { type: 'tenant-modules', id: installed.installId } } };
      const plan = await call(request, admin, 'POST', '/api/tenant-module-plans', {
        data: { type: 'tenant-module-plans', attributes: { operation: 'uninstall', removeData: true }, relationships: rel },
      });
      if (plan.status === 200) {
        await call(request, admin, 'POST', '/api/tenant-module-applies', {
          data: {
            type: 'tenant-module-applies',
            attributes: { operation: 'uninstall', removeData: true, planDigest: resourceOf(plan).id, allowDestructive: true },
            relationships: rel,
          },
        });
      }
      if (installed.registered && platform !== null) await call(request, platform, 'DELETE', `${REGISTRY}/${installed.versionId}`);
    }
  } finally {
    await setup.fixture?.close();
  }
}
