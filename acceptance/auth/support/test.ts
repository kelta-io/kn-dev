/**
 * The suite's `test`: Playwright's, with the module fixture as a worker fixture. Not a test file.
 * The fixture is acceptance/modules' (`../../modules/support/module-fixture.mjs`, framework-free,
 * so this suite stays installable on its own): it starts once per worker, on first use, and stops
 * when the worker ends. The suite runs one worker (playwright.config.ts), because the fixture
 * listens on the one port the stack fetches from (`MODULE_FIXTURE_*`, as in acceptance/modules).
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
