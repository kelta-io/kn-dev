/**
 * P8.03 — the account page's devices (spec: kn-dev/specs/p8/03-native-auth.md, R48, R49). A
 * device-grant session, here a command line's (RFC 8628: its own DPoP key, `User-Agent`
 * `kn-cli/…`), is approved on `/<slug>/account/devices/approve?code=…` by the signed-in admin,
 * listed on `/<slug>/account/devices`, and signed out there: its refresh token is then
 * `invalid_grant`.
 *
 * Kelta Next only. Tagged for p8/03 (`forSlice`): skipped until the stack has the slice. The
 * device client is config.json's `nativeClientId` (default `kelta-native`, which has
 * `deviceGrant`). Tokens are never printed. Environment: see ../../support/ui.ts.
 */
import { createHash, generateKeyPairSync, randomBytes, sign, type KeyObject } from 'node:crypto';
import type { APIRequestContext } from '@playwright/test';
import { SLUG, UI_BASE_URL, expect, issuerOf, requireSlices, tenantPath, test, waitForContentReady } from '../../support/ui';
import { forSlice } from '../../support/slices';

const DEVICE_CODE_GRANT = 'urn:ietf:params:oauth:grant-type:device_code';
const USER_AGENT = 'kn-cli/1.0 (macOS 26; acceptance)';

/** A P-256 DPoP key and RFC 9449 proofs. */
class DpopKey {
  private readonly key: KeyObject;
  readonly jwk: { kty: string; crv: string; x: string; y: string };

  constructor() {
    const { privateKey, publicKey } = generateKeyPairSync('ec', { namedCurve: 'P-256' });
    this.key = privateKey;
    const jwk = publicKey.export({ format: 'jwk' });
    this.jwk = { kty: 'EC', crv: 'P-256', x: String(jwk.x), y: String(jwk.y) };
  }

  get jkt(): string {
    const { crv, kty, x, y } = this.jwk;
    return createHash('sha256').update(JSON.stringify({ crv, kty, x, y })).digest('base64url');
  }

  proof(htu: string): string {
    const part = (value: unknown) => Buffer.from(JSON.stringify(value)).toString('base64url');
    const input = `${part({ typ: 'dpop+jwt', alg: 'ES256', jwk: this.jwk })}.${part({
      htm: 'POST',
      htu,
      iat: Math.floor(Date.now() / 1000),
      jti: randomBytes(16).toString('base64url'),
    })}`;
    const signature = sign('sha256', Buffer.from(input), { key: this.key, dsaEncoding: 'ieee-p1363' });
    return `${input}.${signature.toString('base64url')}`;
  }
}

async function nativeClientId(request: APIRequestContext): Promise<string> {
  const config = (await (await request.get(`${UI_BASE_URL}/ui/shell/config.json`)).json()) as { nativeClientId?: unknown };
  return typeof config.nativeClientId === 'string' ? config.nativeClientId : 'kelta-native';
}

test.describe('Devices', forSlice('p8/03'), () => {
  requireSlices();

  test('sign out a CLI session from the account page', async ({ page, request }) => {
    const issuer = await issuerOf(request);
    const metadata = (await (await request.get(issuer.discovery)).json()) as { device_authorization_endpoint?: unknown };
    expect(typeof metadata.device_authorization_endpoint).toBe('string');
    const clientId = await nativeClientId(request);
    const key = new DpopKey();

    // The command line asks for a code.
    const issued = await request.post(String(metadata.device_authorization_endpoint), {
      form: { client_id: clientId, dpop_jkt: key.jkt },
      headers: { 'User-Agent': USER_AGENT },
    });
    expect(issued.status()).toBe(200);
    const codes = (await issued.json()) as { device_code: string; user_code: string; verification_uri_complete: string };
    expect(new URL(codes.verification_uri_complete).pathname).toBe(`/${SLUG}/account/devices/approve`);

    // The signed-in user approves it on the form, prefilled from the link.
    await page.goto(tenantPath(`/account/devices/approve?code=${encodeURIComponent(codes.user_code)}`));
    await expect(page.getByTestId('device-approval-code')).toHaveValue(codes.user_code);
    await expect(page.getByTestId('device-approval-warning')).toBeVisible();
    await page.getByTestId('device-approval-approve').click();
    await expect(page.getByTestId('device-approval-outcome')).toBeVisible();

    // The command line redeems the code.
    const poll = (refreshToken?: string) =>
      request.post(issuer.token, {
        form:
          refreshToken === undefined
            ? { grant_type: DEVICE_CODE_GRANT, device_code: codes.device_code, client_id: clientId }
            : { grant_type: 'refresh_token', refresh_token: refreshToken, client_id: clientId },
        headers: { DPoP: key.proof(issuer.token), 'User-Agent': USER_AGENT },
      });
    const redeemed = await poll();
    expect(redeemed.status()).toBe(200);
    const { refresh_token: refreshToken } = (await redeemed.json()) as { refresh_token: string };

    // The devices page lists it with its platform and signs it out after the confirm.
    await page.goto(tenantPath('/account/devices'));
    await waitForContentReady(page, page.getByTestId('device-sessions-table'));
    const row = page.locator('[data-testid^="device-session-row-"]').filter({ hasText: 'kn-cli on macOS' }).first();
    await expect(row).toBeVisible();
    await row.getByRole('button', { name: 'Sign out' }).click();
    await page.getByTestId('device-session-sign-out-confirm').click();
    await expect(row).toHaveCount(0);

    const refused = await poll(refreshToken);
    expect(refused.status()).toBe(400);
    expect(((await refused.json()) as { error?: unknown }).error).toBe('invalid_grant');
  });
});
