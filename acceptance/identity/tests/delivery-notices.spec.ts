/** P2/17 R9: a committed lock and a committed password change each mail their linkless notice. */
import { expect, test } from '@playwright/test';
import {
  adminForMutation, Browser, changePassword, deleteSetting, expectPasswordChanged, newPassword, newUser,
  putSetting, setUserStatus, signInWith, spa, stored,
} from '../support/sessions';
import { invitationMailIds, nextNotice } from '../support/invitation-mail';
import { forSlice } from '../support/slices';

test.describe('P2.17 security notices', forSlice('p2/17'), () => {
  test('a password change mails one linkless notice', async ({ playwright, request }) => {
    if (!spa) throw new Error('P2/17 notices require the configured refresh-token client');
    const api = adminForMutation();
    const user = await newUser(playwright, request, api);
    const browser = await Browser.open(playwright);
    try {
      const tokens = await signInWith(browser, spa, { username: user.email, password: user.password });
      // The claim that set the first password has its own notice: settle it before the change.
      await nextNotice(user.email, [], /password changed/i);
      const prior = await invitationMailIds(user.email);
      expectPasswordChanged(await changePassword(request, tokens.accessToken, { currentPassword: user.password, newPassword: newPassword() }));
      expect(await nextNotice(user.email, prior, /password changed/i)).toMatch(/password changed/i);
    } finally {
      await browser.dispose();
      await setUserStatus(request, api, user.id, 'INACTIVE');
    }
  });

  test('the attempt that locks an account mails the lock notice', async ({ playwright, request }) => {
    if (!spa) throw new Error('P2/17 notices require the configured refresh-token client');
    const api = adminForMutation();
    expect(stored(await putSetting(request, api, 'identity.password.lockout-threshold', 'tenant', 3))).toBe(true);
    const user = await newUser(playwright, request, api);
    const browser = await Browser.open(playwright);
    try {
      const tokens = await signInWith(browser, spa, { username: user.email, password: user.password });
      const prior = await invitationMailIds(user.email);
      for (let i = 0; i < 3; i++) {
        const refused = await changePassword(request, tokens.accessToken, { currentPassword: `${user.password}-wrong-${i}`, newPassword: newPassword() });
        expect(refused.status, `attempt ${i + 1}`).toBe(400);
      }
      expect(await nextNotice(user.email, prior, /lock/i)).toMatch(/lock/i);
    } finally {
      await browser.dispose();
      await deleteSetting(request, api, 'identity.password.lockout-threshold', 'tenant');
      await setUserStatus(request, api, user.id, 'INACTIVE');
    }
  });
});
