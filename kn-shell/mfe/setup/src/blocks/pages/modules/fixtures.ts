// Test data of the modules blocks' tests: the seeded modules routes (kn-dev spec p4/09 Annex A) and
// the server's answers as kn-protocol shapes them. Imported by tests only.
import { COLLECTIONS } from '../../../api.ts';

export const INSTALL_ID = '0193f5b0-1c2d-7e3f-8a4b-5c6d7e8f9a0b';
export const VERSION_ID = '0193f6d4-0000-7000-8000-000000000001';
export const NEXT_VERSION_ID = '0193f6d4-0000-7000-8000-000000000002';
export const APPLY_ID = '0193f6d4-0000-7000-8000-0000000000a1';
export const DIGEST = 'a'.repeat(64);
export const OTHER_DIGEST = 'b'.repeat(64);

const row = (name: string, path: string) => ({
  id: name,
  name,
  path,
  area: 'setup',
  chrome: 'setup',
  target: { kind: 'view', ref: name },
  title: name,
  description: null as string | null,
  icon: null as string | null,
  permissions: ['MANAGE_MODULES', 'VIEW_SETUP'],
  setupCategory: null as string | null,
  enabled: true,
  sortOrder: 0,
});

/** The route names a seeded view passes the blocks, as test rows. */
export const ROUTES = {
  list: 'test.modules',
  install: 'test.modules.install',
  upgrade: 'test.modules.upgrade',
  uninstall: 'test.modules.uninstall',
  detail: 'test.modules.detail',
  version: 'test.registry.version',
  item: 'test.config.record',
} as const;

export const MODULE_ROWS = [
  row(ROUTES.list, '/setup/modules'),
  row(ROUTES.install, '/setup/modules/install/:version'),
  row(ROUTES.upgrade, '/setup/modules/:id/upgrade/:version'),
  row(ROUTES.uninstall, '/setup/modules/:id/uninstall'),
  row(ROUTES.detail, '/setup/modules/:id'),
  row(ROUTES.version, '/setup/module-registry/:id'),
  row(ROUTES.item, '/setup/config/:collection/:id'),
];

const HELD = { VIEW_SETUP: true, CUSTOMIZE_APPLICATION: true };
export const MODULE_ADMIN: Record<string, boolean> = { ...HELD, MANAGE_MODULES: true, MANAGE_TENANTS: true };
export const MODULE_READER: Record<string, boolean> = { ...HELD, MANAGE_MODULES: false, MANAGE_TENANTS: false };

export const UI_DISCLOSURE =
  "This module's screens run inside Kelta with the full access of whoever opens them, in every workspace that person is signed in to, platform administration included.";

export const versionResource = (overrides: Record<string, unknown> = {}, id = VERSION_ID) => ({
  type: 'module-versions',
  id,
  attributes: {
    moduleId: 'acc-billing',
    version: '1.0.0',
    name: 'Billing',
    description: null,
    author: 'Acme',
    tier: 'tenant',
    source: 'tenant',
    origin: 'fetched',
    url: 'https://modules.example.com/kn-module.json',
    baseUrl: 'https://billing.example.com',
    manifestSha256: 'c'.repeat(64),
    packageSha256: 'd'.repeat(64),
    uiSha256: null,
    bytes: 1200,
    files: [
      { kind: 'manifest', path: 'kn-module.json', sha256: 'c'.repeat(64), bytes: 700 },
      { kind: 'package', path: 'kn-package.json', sha256: 'd'.repeat(64), bytes: 500 },
    ],
    withdrawn: false,
    createdAt: '2026-11-13T00:00:00Z',
    ...overrides,
  },
  links: { self: `/api/module-versions/${id}` },
});

export const installResource = (overrides: Record<string, unknown> = {}) => ({
  type: 'tenant-modules',
  id: INSTALL_ID,
  attributes: {
    moduleId: 'acc-billing',
    name: 'Billing',
    version: '1.0.0',
    tier: 'tenant',
    source: 'tenant',
    origin: 'fetched',
    url: null,
    baseUrl: 'https://billing.example.com',
    enabled: true,
    status: 'active',
    lastError: null,
    acknowledgedVersion: '1.0.0',
    noticeSequence: 1,
    deliveredSequence: 1,
    grants: { system: ['API_ACCESS'], objects: [{ collection: 'invoices', actions: ['read'] }], fields: [] },
    settings: {},
    resolvedSettings: {},
    health: { state: 'ok', consecutiveFailures: 0, lastFailure: null, since: null, retryAt: null },
    deadLetters: 0,
    installedAt: '2026-11-13T00:00:00Z',
    upgradedAt: null,
    updatedAt: '2026-11-13T00:00:00Z',
    ...overrides,
  },
  relationships: {
    moduleVersion: { data: { type: 'module-versions', id: VERSION_ID } },
    principal: { data: null },
    installedBy: { data: null },
    lastApply: { data: { type: 'tenant-module-applies', id: APPLY_ID } },
  },
  links: { self: `/api/tenant-modules/${INSTALL_ID}` },
});

/** A plan with every section of kn-dev spec p4/03 Annex B filled. */
export const planAttributes = (overrides: Record<string, unknown> = {}) => ({
  operation: 'install',
  digest: DIGEST,
  moduleId: 'acc-billing',
  fromVersion: null,
  toVersion: '1.0.0',
  empty: false,
  consent: {
    grants: {
      system: [{ name: 'API_ACCESS', setupGrade: false, dataWide: false, own: false }],
      objects: [{ collection: 'invoices', actions: ['read', 'create'], own: true }],
      fields: [{ collection: 'invoices', field: 'total', visibility: 'READ_ONLY', own: false }],
    },
    capabilities: [
      { kind: 'action', key: 'charge', runtime: 'http', async: false, permission: null, timeoutMs: 30000 },
      {
        kind: 'hook',
        key: 'guard',
        runtime: 'wasm',
        collections: ['invoices'],
        events: ['beforeCreate'],
        reads: ['customers'],
        writes: ['total'],
        guestWritable: true,
        disclosure: 'This hook runs before every invoice is created.',
      },
      {
        kind: 'route',
        key: 'stripe-webhook',
        path: '/modules/acc-billing/webhooks/stripe',
        methods: ['POST'],
        routeKind: 'http',
        auth: 'public',
        permission: null,
        disclosure: 'Anyone can call this route without signing in.',
      },
    ],
    egress: ['api.stripe.com:443'],
    credentials: [{ key: 'stripe', type: 'api-key', present: false }],
    requires: [{ port: 'notify.send', version: 1, optional: false, provider: null, description: 'Sends receipts' }],
    ui: {
      sha256: 'e'.repeat(64),
      runs: 'same-origin',
      components: [{ key: 'acc-billing.invoice', displayName: 'Invoice', placements: ['view'] }],
      disclosure: UI_DISCLOSURE,
    },
    widened: [{ kind: 'egress', pointer: '/egress/hosts/0', before: null, after: 'api.stripe.com:443' }],
  },
  package: {
    steps: [
      { action: 'create', type: COLLECTIONS, key: 'invoices', decision: 'create' },
      { action: 'delete', type: COLLECTIONS, key: 'old_invoices', decision: 'delete', records: null },
    ],
    adopted: [{ type: COLLECTIONS, key: 'customers' }],
    kept: [{ type: COLLECTIONS, key: 'payments', reason: 'has-data' }],
    dataStays: { collections: ['payments'], note: 'These collections keep their records.' },
  },
  access: [],
  destructive: [{ type: COLLECTIONS, key: 'old_invoices' }],
  blockers: [],
  warnings: [{ code: 'ADOPTED', detail: 'The collection customers exists and is adopted.' }],
  settings: [{ key: 'greeting', displayName: 'Greeting', default: 'hi', set: false, value: 'hi', dropped: false }],
  ...overrides,
});

export const planDocument = (overrides: Record<string, unknown> = {}) => {
  const attributes = planAttributes(overrides);
  return { data: { type: 'tenant-module-plans', id: attributes.digest, attributes } };
};

export const errorDocument = (status: number, code: string, detail: string, extra: Record<string, unknown> = {}) => ({
  errors: [{ status: String(status), code, detail, ...extra }],
});
