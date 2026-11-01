/**
 * Kelta Next suite for kn-acceptance `kn/ui/` (spec 11 §6, Q17): the setup project.
 * Status: not yet run. Environment: see ../../support.ts.
 *
 * Signs in through kn-identity's form once per run, the way a person does, and saves the
 * browser state for the suites. There is no direct-login token injection and no test writes
 * the shell's session format.
 */
import { test as setup } from '@playwright/test';
import { ADMIN, MEMBER, SIGNED_OUT, STORAGE, signInThroughForm } from '../../support';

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
