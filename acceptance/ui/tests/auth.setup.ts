/**
 * Kelta Next suite for kn-acceptance `kn/ui/` (spec 11 §6, Q17): the setup project.
 * Status: not yet run. Environment: see ../support/ui.ts.
 *
 * Signs in through kn-identity's form once per run, the way a person does, and saves the
 * browser state for the suites: the shell's session in localStorage and, from 09b, the
 * HttpOnly refresh cookie on the issuer (review 2026-11-01, finding 2). There is no
 * direct-login token injection, and the setup writes nothing of the shell's session format.
 */
import { test as setup } from '@playwright/test';
import { ADMIN, MEMBER, SIGNED_OUT, STORAGE, signInThroughForm } from '../support/ui';

setup.use({ storageState: SIGNED_OUT });

setup('sign in as the admin', async ({ page }) => {
  setup.setTimeout(120_000);
  await signInThroughForm(page, ADMIN);
  await page.context().storageState({ path: STORAGE.admin });
});

setup('sign in as the member user', async ({ page }) => {
  setup.skip(MEMBER === null, 'UI_MEMBER_USERNAME and UI_MEMBER_PASSWORD not set');
  setup.setTimeout(120_000);
  await signInThroughForm(page, MEMBER as NonNullable<typeof MEMBER>);
  await page.context().storageState({ path: STORAGE.member });
});
