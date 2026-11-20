/**
 * The suite's `test`: Playwright's, with the module fixture (acceptance/modules'
 * support/module-fixture.mjs, framework-free) as a worker fixture. Not a test file. The fixture's
 * proxy (spec p4/10 C35) is how the stack reaches a real module running beside it; the fixture also
 * serves the small test packages a case registers. The suite runs one worker
 * (playwright.config.ts), because the fixture listens on the one port the stack fetches from.
 */
import { test as base } from '@playwright/test';

import { startModuleFixture, type ModuleFixture } from '../../modules/support/module-fixture.mjs';

export const test = base.extend<object, { moduleFixture: ModuleFixture }>({
  moduleFixture: [
    // biome-ignore lint/correctness/noEmptyPattern: Playwright reads a fixture's dependencies from this pattern.
    async ({}, use) => {
      const fixture = await startModuleFixture();
      await use(fixture);
      await fixture.close();
    },
    { scope: 'worker' },
  ],
});

export { expect } from '@playwright/test';
