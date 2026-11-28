import { screen } from '@testing-library/react';
import { describe, expect, it } from 'vitest';
import { type ApiRequest, jsonApi, list } from '../../../../../../src/testing/shell.tsx';
import { renderBlock } from '../../../testing.tsx';
import { APPLY_ID, INSTALL_ID, installResource, MODULE_ADMIN, VERSION_ID, versionResource } from './fixtures.ts';
import { ModuleContents, SECTIONS } from './ModuleContents.tsx';

const OTHER_INSTALL = '0193f5b0-1c2d-7e3f-8a4b-5c6d7e8f9a0c';
const OTHER_VERSION = '0193f6d4-0000-7000-8000-00000000000d';

const file = (path: string, value: unknown) => ({ path, content: JSON.stringify(value) });

const MANIFEST = {
  protocolVersion: 2,
  id: 'acc-billing',
  version: '1.0.0',
  name: 'Billing',
  package: { path: 'kn-package.json', sha256: 'd'.repeat(64) },
  ui: { manifest: { path: 'ui/ui-manifest.json', sha256: 'e'.repeat(64) } },
  actions: [{ key: 'ping', timeoutMs: 5000, async: { maxDurationSeconds: 60 } }],
  jobs: [{ key: 'sweep' }],
  subscriptions: [{ key: 'changes', eventTypes: ['record.created'], collections: ['invoices'] }],
  hooks: [{ key: 'guard', runtime: 'wasm', collections: ['invoices'], events: ['beforeCreate'] }],
  validators: [{ key: 'totals', runtime: 'wasm', collections: ['invoices'], operations: ['create'] }],
  provides: [{ port: 'billing.entitlements', version: 1, operations: [{ op: 'check' }] }],
  requires: [{ port: 'notify.send', version: 1 }],
};

const PACKAGE = {
  formatVersion: 1,
  files: [
    file('package.json', { formatVersion: 1, id: 'acc-billing' }),
    file('records/flow-tools.json', {
      collection: 'flow-tools',
      records: [{ key: 'acc-billing.ping', displayName: 'Ping the module' }],
    }),
    file('records/scheduled-jobs.json', {
      collection: 'scheduled-jobs',
      records: [{ key: 'nightly', jobType: 'acc-billing.sweep', schedule: '0 3 * * *' }],
    }),
    file('records/event-types.json', {
      collection: 'event-types',
      records: [{ eventType: 'acc-billing.paid', displayName: 'Paid', triggerable: true }],
    }),
    file('records/ui-views.json', {
      collection: 'ui-views',
      records: [{ name: 'acc-billing.invoice', displayName: 'Invoice' }],
    }),
    file('records/ui-routes.json', {
      collection: 'ui-routes',
      records: [{ name: 'acc-billing.invoices', path: '/app/invoices' }],
    }),
    file('module-routes.json', {
      formatVersion: 1,
      routes: [
        { key: 'hook', path: '/hook', methods: ['POST'], auth: 'public' },
        { key: 'plans', path: '/', methods: ['GET'], auth: 'required', permission: 'API_ACCESS' },
      ],
    }),
  ],
};

const DECLARED = versionResource({ manifest: MANIFEST, package: PACKAGE });

function api(extra: Record<string, (request: ApiRequest) => Response> = {}) {
  return {
    [`GET /api/tenant-modules/${INSTALL_ID}`]: () => jsonApi(200, { data: installResource() }),
    [`GET /api/module-versions/${VERSION_ID}`]: () => jsonApi(200, { data: DECLARED }),
    [`GET /api/tenant-module-applies/${APPLY_ID}`]: () =>
      jsonApi(200, {
        data: {
          type: 'tenant-module-applies',
          id: APPLY_ID,
          attributes: { egress: ['api.stripe.com:443'], credentials: [{ key: 'stripe', type: 'api-key' }] },
        },
      }),
    'GET /api/tenant-modules': () =>
      list(
        [
          installResource(),
          {
            ...installResource({ moduleId: 'kn-notify', name: 'Notify' }),
            id: OTHER_INSTALL,
            relationships: { moduleVersion: { data: { type: 'module-versions', id: OTHER_VERSION } } },
          },
        ],
        '/api/tenant-modules',
      ),
    [`GET /api/module-versions/${OTHER_VERSION}`]: () =>
      jsonApi(200, {
        data: versionResource(
          {
            moduleId: 'kn-notify',
            manifest: {
              provides: [{ port: 'notify.send', version: 1, operations: [{ op: 'send' }] }],
              requires: [{ port: 'billing.entitlements', version: 1 }],
            },
          },
          OTHER_VERSION,
        ),
      }),
    ...extra,
  };
}

describe('kn.module-contents (kn-dev spec p4/09 C12)', () => {
  it('each section from a manifest and package', async () => {
    const view = renderBlock(
      () => (
        <>
          {SECTIONS.map((section) => (
            <ModuleContents
              key={section}
              testId={`view-node-${section}`}
              nodeId={section}
              storageKey={`test/${section}`}
              props={{ section, install: INSTALL_ID }}
              slots={{}}
              on={{}}
              pending={false}
              form={{}}
            />
          ))}
        </>
      ),
      {},
      { system: MODULE_ADMIN, api: api() },
    );
    expect(await screen.findByTestId('module-contents-actions-ping')).toHaveTextContent('Ping the module');
    expect(screen.getByTestId('module-contents-actions-ping')).toHaveTextContent('async');
    expect(screen.getByTestId('module-contents-actions-ping')).toHaveTextContent('timeoutMs: 5000');
    expect(await screen.findByTestId('module-contents-access-API_ACCESS')).toBeVisible();
    expect(screen.getByTestId('module-contents-access-invoices')).toHaveTextContent('read');
    expect(await screen.findByTestId('module-contents-access-api.stripe.com:443')).toHaveTextContent('egress');
    expect(screen.getByTestId('module-contents-access-stripe')).toHaveTextContent('api-key');
    expect(screen.getByTestId('module-contents-jobs-sweep')).toHaveTextContent('nightly 0 3 * * *');
    expect(screen.getByTestId('module-contents-subscriptions-changes')).toHaveTextContent('record.created');
    expect(screen.getByTestId('module-contents-events-acc-billing.paid')).toHaveTextContent('triggerable');
    expect(screen.getByTestId('module-contents-routes-hook')).toHaveTextContent('public');
    expect(screen.getByTestId('module-contents-routes-plans')).toHaveTextContent('API_ACCESS');
    expect(screen.getByTestId('module-contents-extensions-guard')).toHaveTextContent('hook');
    expect(screen.getByTestId('module-contents-extensions-totals')).toHaveTextContent('validator');
    // A module's UI is its views and routes (kn-dev spec p4/16): no bundle line.
    expect(screen.queryByTestId('module-contents-ui-bundle')).toBeNull();
    expect(screen.getByTestId('module-contents-ui-acc-billing.invoice')).toHaveTextContent('Invoice');
    expect(screen.getByTestId('module-contents-ui-acc-billing.invoices')).toHaveTextContent('/app/invoices');
    expect(screen.getByTestId('module-contents-files-kn-module.json')).toHaveTextContent('700 B');
    // Ports are decided among the tenant's installs.
    expect(await screen.findByTestId('module-contents-ports-billing.entitlements')).toHaveTextContent(
      'requiredBy: kn-notify',
    );
    expect(screen.getByTestId('module-contents-ports-notify.send')).toHaveTextContent('provider: kn-notify');
    // The version is read once per query with its opt-in members.
    const read = view.requests.find((request) => request.path === `/api/module-versions/${VERSION_ID}`);
    const fields = read?.query.get('fields[module-versions]')?.split(',') ?? [];
    expect(fields).toEqual(expect.arrayContaining(['manifest', 'package', 'files']));
    expect(view.requests.filter((request) => request.path === `/api/module-versions/${VERSION_ID}`)).toHaveLength(1);
  });

  it("a route's public URL", async () => {
    renderBlock(ModuleContents, { section: 'routes', install: INSTALL_ID }, { system: MODULE_ADMIN, api: api() });
    expect(await screen.findByTestId('module-route-url-hook')).toHaveTextContent(
      `${window.location.origin}/acme-co/modules/acc-billing/hook`,
    );
    // The prefix itself, for the path `/`.
    expect(screen.getByTestId('module-route-url-plans').textContent).toBe(
      `${window.location.origin}/acme-co/modules/acc-billing`,
    );
  });

  it('a registry version is read from the platform store, with an empty section', async () => {
    const view = renderBlock(
      ModuleContents,
      { section: 'jobs', version: VERSION_ID, scope: 'platform' },
      {
        system: MODULE_ADMIN,
        api: {
          [`GET /api/admin/module-versions/${VERSION_ID}`]: () =>
            jsonApi(200, {
              data: versionResource({ manifest: { id: 'acc-billing' }, package: { formatVersion: 1, files: [] } }),
            }),
        },
      },
    );
    expect(await screen.findByTestId('module-contents-jobs-empty')).toBeVisible();
    expect(view.requests.some((request) => request.path.startsWith('/api/tenant-modules'))).toBe(false);
  });
});
