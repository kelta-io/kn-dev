import { readdirSync, readFileSync } from 'node:fs';
import { join } from 'node:path';
import { screen, within } from '@testing-library/react';
import { describe, expect, it } from 'vitest';
import { jsonApi } from '../../../../../../src/testing/shell.tsx';
import { renderBlock } from '../../../testing.tsx';
import {
  APPLY_ID,
  DIGEST,
  INSTALL_ID,
  installResource,
  MODULE_ADMIN,
  MODULE_ROWS,
  planDocument,
  ROUTES,
  VERSION_ID,
  versionResource,
} from './fixtures.ts';
import { ModuleHeader } from './ModuleHeader.tsx';
import { ModulePlan } from './ModulePlan.tsx';

const DIR = join(process.cwd(), 'mfe', 'setup', 'src', 'blocks', 'pages', 'modules');

/** What a credential in a request or in a block's state would be called. */
const SECRET = /token|secret|authorization|bearer|assertion|password|credentialValue/i;

function keysOf(value: unknown): string[] {
  if (Array.isArray(value)) {
    return value.flatMap(keysOf);
  }
  if (typeof value === 'object' && value !== null) {
    return Object.entries(value).flatMap(([key, inner]) => [key, ...keysOf(inner)]);
  }
  return [];
}

describe('blocks::tests', () => {
  it('blocks::tests::no_module_block_holds_a_token', async () => {
    // The source: no module block reads, stores or names a token, and none touches browser storage.
    const sources = readdirSync(DIR).filter(
      (name) => /\.tsx?$/.test(name) && !/\.test\.tsx?$/.test(name) && name !== 'fixtures.ts',
    );
    expect(sources.length).toBeGreaterThanOrEqual(8);
    for (const name of sources) {
      const code = readFileSync(join(DIR, name), 'utf8').replace(/\/\/[^\n]*/g, '');
      expect([name, /localStorage|sessionStorage|document\.cookie|indexedDB/.test(code)]).toEqual([name, false]);
      expect([name, /Kn-Access-Token|access_token|Bearer|Authorization/.test(code)]).toEqual([name, false]);
    }

    // The requests: a plan, a consent and a lifecycle change carry no credential member.
    const view = renderBlock(
      ModulePlan,
      { operation: 'install', version: VERSION_ID, routes: { done: ROUTES.detail, list: ROUTES.list } },
      {
        rows: MODULE_ROWS,
        system: MODULE_ADMIN,
        api: {
          [`GET /api/module-versions/${VERSION_ID}`]: () => jsonApi(200, { data: versionResource() }),
          'POST /api/tenant-module-plans': () => jsonApi(200, planDocument({ destructive: [] })),
          'POST /api/tenant-module-applies': () =>
            jsonApi(201, {
              data: {
                type: 'tenant-module-applies',
                id: APPLY_ID,
                attributes: { operation: 'install', planDigest: DIGEST },
                relationships: { tenantModule: { data: { type: 'tenant-modules', id: INSTALL_ID } } },
              },
            }),
        },
      },
    );
    await view.user.click(await screen.findByTestId('module-plan-review'));
    const dialog = within(await screen.findByTestId('consent-dialog'));
    await view.user.click(dialog.getByTestId('consent-accept'));
    await view.user.click(dialog.getByTestId('consent-confirm'));
    view.unmount();
    const header = renderBlock(
      ModuleHeader,
      { install: INSTALL_ID, routes: {} },
      {
        system: MODULE_ADMIN,
        api: {
          [`GET /api/tenant-modules/${INSTALL_ID}`]: () => jsonApi(200, { data: installResource() }),
          [`PATCH /api/tenant-modules/${INSTALL_ID}`]: () =>
            jsonApi(200, { data: installResource({ enabled: false }) }),
        },
      },
    );
    await header.user.click(await screen.findByTestId('module-disable'));
    await header.user.click(await screen.findByTestId('module-toggle-confirm'));
    const requests = [...view.requests, ...header.requests];
    expect(requests.filter((request) => request.method !== 'GET').length).toBeGreaterThanOrEqual(3);
    for (const request of requests) {
      expect([request.path, keysOf(request.body).filter((key) => SECRET.test(key))]).toEqual([request.path, []]);
      expect([request.path, [...request.query.keys()].filter((key) => SECRET.test(key))]).toEqual([request.path, []]);
    }
    expect(window.localStorage.length + window.sessionStorage.length).toBe(0);
  });
});
