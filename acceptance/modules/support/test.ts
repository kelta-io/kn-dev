/**
 * The suite's `test`: Playwright's, with the module fixture (./module-fixture.mjs) as a worker
 * fixture. Not a test file. A case that serves a module version asks for `moduleFixture`; the
 * fixture starts once per worker, on first use, and stops when the worker ends. The suite runs one
 * worker (playwright.config.ts), because the fixture listens on the one port the stack fetches from.
 *
 *   import { expect, test } from '../support/test';
 *
 *   test('…', forSlice('p4/01'), async ({ request, moduleFixture }) => {
 *     const space = moduleFixture.space('register');
 *     const url = space.serve('kn-module.json', { body: JSON.stringify(manifest) });
 *     …
 *   });
 */
import { test as base } from '@playwright/test';

import { startModuleFixture, type ModuleFixture } from './module-fixture.mjs';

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
