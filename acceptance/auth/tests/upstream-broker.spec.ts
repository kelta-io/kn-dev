/**
 * P10/14 one upstream OIDC broker (specs/p10/14-upstream-oidc-broker.md §6): `activatePending`
 * (R1-R4), `provisioning.placement` (R5-R12) and `acrValues` / `acceptAcr` (R13-R17). HTTP through
 * the edge; Keycloak through KEYCLOAK_URL. Kelta Next only. Internal rules are kn-core and
 * kn-identity tests.
 */
import { expect, test, type APIRequestContext, type PlaywrightWorkerArgs } from '@playwright/test';
import { adminForMutation, Browser, createUser, retireUser, type TestUser } from '../support/auth';
import { callbackUri, federatedSignIn, Keycloak, needsKeycloak, provider, type ProviderOptions } from '../support/federation';
import { api, codes, patchRow, Undo } from '../support/sign-in';
import { forSlice } from '../support/slices';

test.describe.configure({ mode: 'default' });

test.describe('P10.14 upstream OIDC broker', forSlice('p10/14'), () => {
  const undo = new Undo();
  test.beforeEach(() => { needsKeycloak(); });
  test.afterEach(async () => { await undo.run(); });

  async function setup(playwright: PlaywrightWorkerArgs['playwright'], request: APIRequestContext, options: ProviderOptions) {
    const kc = await Keycloak.open(playwright);
    undo.add(() => kc.dispose());
    const realm = await kc.realm(callbackUri('*'));
    undo.add(() => kc.dropRealm(realm));
    const p = await provider(request, undo, realm, options);
    const admin = adminForMutation();
    const user: TestUser = await createUser(request, admin, 'Standard User');
    undo.add(() => retireUser(request, admin, user.id));
    const account = await kc.user(realm, user.email, true);
    const b = await Browser.open(playwright);
    undo.add(() => b.dispose());
    return { kc, p, user, account, b, admin };
  }

  test('ub › activate_pending_needs_verified_email: the config refuses activatePending on another link rule', async ({ playwright, request }) => {
    const { p, admin } = await setup(playwright, request, { linkRule: 'confirm-password' });
    const response = await patchRow(request, admin, 'oidc-providers', p.id, { activatePending: true });
    expect(response.status()).toBe(400);
    expect(await codes(response)).toContain('OIDC_PROVIDER_ACTIVATE_NEEDS_VERIFIED_EMAIL');
  });

  test('ub › acr_values_shape: more than five values are refused', async ({ playwright, request }) => {
    const { p, admin } = await setup(playwright, request, { linkRule: 'verified-email' });
    const response = await patchRow(request, admin, 'oidc-providers', p.id, { acrValues: ['a', 'b', 'c', 'd', 'e', 'f'] });
    expect(response.status()).toBe(400);
  });

  test('ub › placement_claim_needs_a_pointer: by claim without a pointer is refused', async ({ playwright, request }) => {
    const { p, admin } = await setup(playwright, request, { linkRule: 'verified-email' });
    const response = await api(request, admin).patch(`/api/oidc-providers/${p.id}`, {
      data: { data: { type: 'oidc-providers', id: p.id, attributes: { provisioning: { create: true, placement: { by: 'claim' } } } } },
    });
    expect(response.status()).toBeGreaterThanOrEqual(400);
  });
});
