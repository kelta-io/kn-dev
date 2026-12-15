/**
 * P5.12 — Tenant mail relay (kn-dev specs/p5/12-tenant-mail-relay.md), black-box.
 *
 * A tenant's own SMTP relay is five tenant settings (`notify.relay.*`) and a tenant `smtp-login`
 * credential (spec p3/05). With a relay, every mail of the tenant goes through it, or fails with
 * its code, never through the platform relay; without one, the platform relay carries it. The
 * relay is the stack's stand-in `mailpit-relay` (STARTTLS required, one test-only login), so each
 * case reads both Mailpits: where its mail went and where it did not.
 *
 * The relay cases change the relay tenant's settings (RELAY_TENANT_*), which no other case
 * writes; they run in order and put the relay back after each change. Tenant A is only read
 * from, or refused.
 */
import { expect, test } from '@playwright/test';

import {
  admin,
  call,
  clearTenantValue,
  create,
  expectError,
  member,
  need,
  pat,
  relayAdmin,
  resourceOf,
  setTenantValue,
  show,
  writeTenantValue,
  type Client,
} from '../support/api';
import {
  blockedHost,
  clearRelay,
  createLogin,
  dropLogin,
  expectFailedWith,
  expectNoMail,
  finalMessage,
  finalMessageTo,
  freshRecipient,
  readSetting,
  RELAY_KEYS,
  relayHost,
  relayLogin,
  relayPort,
  setRelay,
  tenantFromAddress,
  testLogin,
  testSend,
  waitForMail,
} from '../support/relay';
import { forSlice } from '../support/slices';

test.describe.serial('P5.12 tenant mail relay', forSlice('p5/12'), () => {
  let relay: Client;
  /** The relay tenant's working login: the stand-in's host, username and password. */
  let loginName = '';
  let loginId: string | null = null;
  const fromAddress = tenantFromAddress();
  const scratch: string[] = [];

  /** Turns the relay tenant's relay on with the working login. */
  async function relayOn(request: Parameters<typeof clearRelay>[0]): Promise<void> {
    await setRelay(request, relay, {
      port: relayPort(),
      tls: 'starttls',
      credential: loginName,
      fromAddress,
      host: relayHost(),
    });
  }

  test.beforeAll(async ({ request }) => {
    relay = relayAdmin();
    await clearRelay(request, relay);
    const { username, password } = relayLogin();
    const login = await createLogin(request, relay, relayHost(), username, password);
    loginId = login.id;
    loginName = String(login.attributes.name);
  });

  test.afterAll(async ({ request }) => {
    await clearRelay(request, relay);
    for (const id of scratch.splice(0)) await dropLogin(request, relay, id);
    await dropLogin(request, relay, loginId);
  });

  // -------------------------------------------------------------------------------------------
  // The settings and the login (C1, C2, C15)
  // -------------------------------------------------------------------------------------------

  test('the relay settings are tenant settings, guarded, with no plaintext transport', async ({ request }) => {
    for (const key of RELAY_KEYS) {
      const setting = await readSetting(request, relay, key);
      const definition = setting.definition as Record<string, unknown>;
      expect(definition, key).toMatchObject({
        owner: 'module:kn-notify',
        category: 'email',
        // The sender address a node may set for its own mail (kn-dev spec p9/08); the rest of the
        // relay is the tenant's alone.
        allowedScopes: key === 'notify.relay.from-address' ? ['tenant', 'org-node'] : ['tenant'],
        exposure: 'admin',
        writePermission: 'MANAGE_EMAIL_RELAY',
      });
    }
    expect((await readSetting(request, relay, 'notify.relay.host')).value).toBeNull();
    expect((await readSetting(request, relay, 'notify.relay.port')).value).toBe(587);
    expect((await readSetting(request, relay, 'notify.relay.tls')).value).toBe('starttls');
    const plaintext = await writeTenantValue(request, relay, 'notify.relay.tls', 'none');
    expect(plaintext.status, show(plaintext)).toBe(400);
    expect((await readSetting(request, relay, 'notify.relay.tls')).value).toBe('starttls');
  });

  test('the relay credential must name an smtp-login credential', async ({ request }) => {
    expectError(await writeTenantValue(request, relay, 'notify.relay.credential', 'acc-relay-no-such-login'), 400, 'reference');
    const other = await create(request, relay, '/api/credentials', 'credentials', {
      name: `acc-relay-gh-${Date.now().toString(36)}`,
      credentialType: 'github-token',
      properties: { apiBaseUrl: 'https://api.github.com', repository: 'example/config' },
    });
    expect(other.status, show(other)).toBe(201);
    const otherId = resourceOf(other).id;
    scratch.push(otherId);
    const wrongType = await writeTenantValue(request, relay, 'notify.relay.credential', String(resourceOf(other).attributes.name));
    expectError(wrongType, 400, 'reference');
    expect((await readSetting(request, relay, 'notify.relay.credential')).value).toBeNull();
  });

  test('a credential the relay names cannot be deleted', async ({ request }) => {
    const { username, password } = relayLogin();
    const spare = await createLogin(request, relay, relayHost(), username, password);
    scratch.push(spare.id);
    await setTenantValue(request, relay, 'notify.relay.credential', String(spare.attributes.name));
    const refused = await call(request, relay, 'DELETE', `/api/credentials/${spare.id}`);
    expectError(refused, 409, 'IN_USE');
    await clearTenantValue(request, relay, 'notify.relay.credential');
    const removed = await call(request, relay, 'DELETE', `/api/credentials/${spare.id}`);
    expect(removed.status, show(removed)).toBe(204);
    scratch.splice(scratch.indexOf(spare.id), 1);
  });

  test('a member cannot change the relay', async ({ request }) => {
    const caller = need(member, 'MEMBER_TOKEN is not set');
    const refused = await writeTenantValue(request, caller, 'notify.relay.host', relayHost());
    expect(refused.status, show(refused)).toBe(403);
    expect((await readSetting(request, admin, 'notify.relay.host')).value).toBeNull();
  });

  test('a PAT cannot change the relay', async ({ request }) => {
    const caller = need(pat, 'API_PAT is not set');
    const refused = await writeTenantValue(request, caller, 'notify.relay.host', relayHost());
    expect(refused.status, show(refused)).toBe(403);
    expect((await readSetting(request, admin, 'notify.relay.host')).value).toBeNull();
  });

  test('a tenant keeps a write-only SMTP login', async ({ request }) => {
    const { username, password } = relayLogin();
    const read = await call(request, relay, 'GET', `/api/credentials/${loginId}`);
    expect(read.status, show(read)).toBe(200);
    expect(resourceOf(read).attributes).toMatchObject({
      credentialType: 'smtp-login',
      properties: { host: relayHost(), username },
      secretSet: true,
    });
    expect(JSON.stringify(read.body).includes(password), `the password leaked: ${show(read)}`).toBe(false);
  });

  // -------------------------------------------------------------------------------------------
  // Which relay carries a tenant's mail (C3, C9, C10, C12)
  // -------------------------------------------------------------------------------------------

  test('without a tenant relay a test send goes through the platform relay', async ({ request }) => {
    await clearRelay(request, relay);
    const to = freshRecipient();
    const sent = await finalMessage(request, relay, await testSend(request, relay, to));
    expect(sent.attributes).toMatchObject({ status: 'SENT', relay: 'platform', templateKey: 'notify.relay_test' });
    const mail = await waitForMail(request, 'platform', to);
    expect(mail.from).not.toBe(fromAddress);
    await expectNoMail(request, 'tenant', to);
  });

  test("with a tenant relay a test send arrives from the tenant's address", async ({ request }) => {
    await relayOn(request);
    const to = freshRecipient();
    const sent = await finalMessage(request, relay, await testSend(request, relay, to));
    expect(sent.attributes).toMatchObject({ status: 'SENT', relay: 'tenant' });
    const mail = await waitForMail(request, 'tenant', to);
    expect(mail.from).toBe(fromAddress);
    expect(mail.subject.length).toBeGreaterThan(0);
    await expectNoMail(request, 'platform', to);
    const listed = await call(request, relay, 'GET', `/api/notify/email-messages?filter%5Brelay%5D=tenant&filter%5Bto%5D=${encodeURIComponent(to)}`);
    expect(listed.status, show(listed)).toBe(200);
    expect((listed.body.data as unknown[]).length, show(listed)).toBe(1);
  });

  test('a user invite of the tenant goes through its relay', async ({ request }) => {
    await relayOn(request);
    const to = freshRecipient();
    const made = await create(request, relay, '/api/users', 'users', { email: to, firstName: 'Relay', lastName: 'Acceptance' });
    expect(made.status, show(made)).toBe(201);
    const invite = await finalMessageTo(request, relay, to);
    expect(invite.attributes).toMatchObject({ status: 'SENT', relay: 'tenant', templateKey: 'user.invite' });
    expect((await waitForMail(request, 'tenant', to)).from).toBe(fromAddress);
    await expectNoMail(request, 'platform', to);
  });

  test("another tenant's mail stays on the platform relay", async ({ request }) => {
    await relayOn(request);
    const to = freshRecipient();
    const sent = await finalMessage(request, admin, await testSend(request, admin, to));
    expect(sent.attributes).toMatchObject({ status: 'SENT', relay: 'platform' });
    await waitForMail(request, 'platform', to);
    await expectNoMail(request, 'tenant', to);
  });

  test('a wrong password fails RELAY_AUTH_REJECTED and never falls back', async ({ request }) => {
    const { username } = relayLogin();
    const wrong = await createLogin(request, relay, relayHost(), username, `wrong-${Date.now().toString(36)}`);
    scratch.push(wrong.id);
    await relayOn(request);
    await setTenantValue(request, relay, 'notify.relay.credential', String(wrong.attributes.name));
    const to = freshRecipient();
    const failed = await finalMessage(request, relay, await testSend(request, relay, to));
    expectFailedWith(failed, 'RELAY_AUTH_REJECTED', to);
    expect(failed.attributes.relay).toBe('tenant');
    await expectNoMail(request, 'tenant', to);
    await expectNoMail(request, 'platform', to);
    await setTenantValue(request, relay, 'notify.relay.credential', loginName);
  });

  test('a relay without a From address fails RELAY_NOT_CONFIGURED', async ({ request }) => {
    await relayOn(request);
    await clearTenantValue(request, relay, 'notify.relay.from-address');
    const to = freshRecipient();
    expectFailedWith(await finalMessage(request, relay, await testSend(request, relay, to)), 'RELAY_NOT_CONFIGURED', to);
    await expectNoMail(request, 'tenant', to);
    await expectNoMail(request, 'platform', to);
    await setTenantValue(request, relay, 'notify.relay.from-address', fromAddress);
  });

  test('a login bound to another host fails CREDENTIAL_BINDING_MISMATCH', async ({ request }) => {
    const { username, password } = relayLogin();
    const elsewhere = await createLogin(request, relay, 'smtp.elsewhere.example.com', username, password);
    scratch.push(elsewhere.id);
    await relayOn(request);
    await setTenantValue(request, relay, 'notify.relay.credential', String(elsewhere.attributes.name));
    const to = freshRecipient();
    expectFailedWith(await finalMessage(request, relay, await testSend(request, relay, to)), 'CREDENTIAL_BINDING_MISMATCH', to);
    await expectNoMail(request, 'tenant', to);
    await expectNoMail(request, 'platform', to);
    await setTenantValue(request, relay, 'notify.relay.credential', loginName);
  });

  test('a port outside the allowed ports fails DESTINATION_BLOCKED', async ({ request }) => {
    await relayOn(request);
    await setTenantValue(request, relay, 'notify.relay.port', 25);
    const to = freshRecipient();
    expectFailedWith(await finalMessage(request, relay, await testSend(request, relay, to)), 'DESTINATION_BLOCKED', to);
    await expectNoMail(request, 'platform', to);
    await setTenantValue(request, relay, 'notify.relay.port', relayPort());
  });

  test('a private address fails DESTINATION_BLOCKED', async ({ request }) => {
    await relayOn(request);
    // No login: the attempt reaches the connection (C8 step 5) without a binding check first.
    await clearTenantValue(request, relay, 'notify.relay.credential');
    await setTenantValue(request, relay, 'notify.relay.host', blockedHost());
    const to = freshRecipient();
    expectFailedWith(await finalMessage(request, relay, await testSend(request, relay, to)), 'DESTINATION_BLOCKED', to);
    await expectNoMail(request, 'platform', to);
    await relayOn(request);
  });

  test('clearing the relay host returns the tenant to the platform relay', async ({ request }) => {
    await relayOn(request);
    await clearTenantValue(request, relay, 'notify.relay.host');
    const to = freshRecipient();
    const sent = await finalMessage(request, relay, await testSend(request, relay, to));
    expect(sent.attributes).toMatchObject({ status: 'SENT', relay: 'platform' });
    await waitForMail(request, 'platform', to);
    await expectNoMail(request, 'tenant', to);
  });

  // -------------------------------------------------------------------------------------------
  // The login test (C11)
  // -------------------------------------------------------------------------------------------

  test('the login test passes against the tenant relay', async ({ request }) => {
    await relayOn(request);
    const tested = await testLogin(request, relay, loginId ?? '');
    expect(tested.status, show(tested)).toBe(201);
    expect(resourceOf(tested).attributes).toMatchObject({ status: 'PASSED', code: 'OK' });
  });

  test('the login test of a wrong password is REJECTED', async ({ request }) => {
    const { username } = relayLogin();
    const wrong = await createLogin(request, relay, relayHost(), username, `wrong-${Date.now().toString(36)}`);
    scratch.push(wrong.id);
    const tested = await testLogin(request, relay, wrong.id);
    expect(tested.status, show(tested)).toBe(201);
    expect(resourceOf(tested).attributes).toMatchObject({ status: 'FAILED', code: 'REJECTED' });
  });

  test('the login test of a blocked destination is DESTINATION_BLOCKED', async ({ request }) => {
    const { username, password } = relayLogin();
    const blocked = await createLogin(request, relay, blockedHost(), username, password);
    scratch.push(blocked.id);
    const tested = await testLogin(request, relay, blocked.id);
    expect(tested.status, show(tested)).toBe(201);
    expect(resourceOf(tested).attributes).toMatchObject({ status: 'FAILED', code: 'DESTINATION_BLOCKED' });
    expect(JSON.stringify(tested.body).includes(password), `the password leaked: ${show(tested)}`).toBe(false);
  });
});
