import { screen, within } from '@testing-library/react';
import { describe, expect, it } from 'vitest';
import { jsonApi, list } from '../../../../../../src/testing/shell.tsx';
import { renderBlock } from '../../../testing.tsx';
import {
  INSTALL_ID,
  installResource,
  MODULE_ADMIN,
  MODULE_ROWS,
  ROUTES,
  VERSION_ID,
  versionResource,
} from './fixtures.ts';
import { ModuleResources } from './ModuleResources.tsx';

const RECORD_ID = '0193f6d4-0000-7000-8000-0000000000b7';

const item = (type: string, key: string, attributes: Record<string, unknown>) => ({
  type: 'config-items',
  id: `${type}:${key}`,
  attributes: {
    key,
    provenance: 'module:acc-billing',
    modified: false,
    deleted: false,
    packageUpdate: false,
    ...attributes,
  },
});

const PACKAGE = {
  formatVersion: 1,
  files: [
    { path: 'package.json', content: '{}' },
    { path: 'records/collections.json', content: '{"collection":"collections","records":[]}' },
    { path: 'records/permissions.json', content: '{"collection":"permissions","records":[]}' },
    { path: 'module-routes.json', content: '{"formatVersion":1,"routes":[]}' },
  ],
};

describe('kn.module-resources (kn-dev spec p4/09 C12, C15)', () => {
  it('one read per packaged type', async () => {
    const view = renderBlock(
      ModuleResources,
      { install: INSTALL_ID, routes: { item: ROUTES.item } },
      {
        rows: MODULE_ROWS,
        system: MODULE_ADMIN,
        api: {
          [`GET /api/tenant-modules/${INSTALL_ID}`]: () => jsonApi(200, { data: installResource() }),
          [`GET /api/module-versions/${VERSION_ID}`]: () =>
            jsonApi(200, { data: versionResource({ package: PACKAGE }) }),
          'GET /api/admin/config/types/collections/items': () =>
            list(
              [
                item('collections', 'invoices', { ownership: 'created', modified: true, recordId: RECORD_ID }),
                item('collections', 'customers', { ownership: 'adopted', recordId: null, deleted: true }),
              ],
              '/api/admin/config/types/collections/items',
            ),
          'GET /api/admin/config/types/permissions/items': () =>
            list(
              [item('permissions', 'ACC_BILLING__VIEW', { ownership: 'created' })],
              '/api/admin/config/types/permissions/items',
            ),
        },
      },
    );
    expect(await screen.findByTestId('module-resource-collections-invoices-ownership')).toHaveTextContent('created');
    expect(screen.getByTestId('module-resource-collections-customers-ownership')).toHaveTextContent('adopted');
    expect(screen.getByTestId('module-resource-collections-invoices-modified')).toBeVisible();
    expect(screen.queryByTestId('module-resource-collections-customers-modified')).toBeNull();
    expect(screen.getByTestId('module-resource-permissions-ACC_BILLING__VIEW')).toBeVisible();
    // A row links by its record id (`{collection, id}`); a deleted package item has none, and no link.
    const linked = within(screen.getByTestId('module-resource-collections-invoices'));
    expect(linked.getByRole('link', { name: 'invoices' })).toBeVisible();
    expect(within(screen.getByTestId('module-resource-collections-customers')).queryByRole('link')).toBeNull();
    expect(within(screen.getByTestId('module-resource-permissions-ACC_BILLING__VIEW')).queryByRole('link')).toBeNull();
    const reads = view.requests.filter((request) => request.path.startsWith('/api/admin/config/types/'));
    expect(reads.map((request) => request.path).sort()).toEqual([
      '/api/admin/config/types/collections/items',
      '/api/admin/config/types/permissions/items',
    ]);
    for (const read of reads) {
      expect(read.query.get('filter[provenance]')).toBe('module:acc-billing');
    }
  });

  it('a package without rows shows the empty state', async () => {
    renderBlock(
      ModuleResources,
      { install: INSTALL_ID },
      {
        system: MODULE_ADMIN,
        api: {
          [`GET /api/tenant-modules/${INSTALL_ID}`]: () => jsonApi(200, { data: installResource() }),
          [`GET /api/module-versions/${VERSION_ID}`]: () =>
            jsonApi(200, { data: versionResource({ package: { formatVersion: 1, files: [] } }) }),
        },
      },
    );
    expect(await screen.findByTestId('module-resources-empty')).toBeVisible();
  });
});
