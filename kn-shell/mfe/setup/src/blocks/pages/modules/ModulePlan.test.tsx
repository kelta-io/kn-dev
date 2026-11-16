import { screen, waitFor, within } from '@testing-library/react';
import { describe, expect, it } from 'vitest';
import { type ApiRequest, jsonApi } from '../../../../../../src/testing/shell.tsx';
import { renderBlock } from '../../../testing.tsx';
import {
  APPLY_ID,
  DIGEST,
  errorDocument,
  INSTALL_ID,
  installResource,
  MODULE_ADMIN,
  MODULE_ROWS,
  OTHER_DIGEST,
  planDocument,
  ROUTES,
  UI_DISCLOSURE,
  VERSION_ID,
  versionResource,
} from './fixtures.ts';
import { ModulePlan } from './ModulePlan.tsx';

const PLANS = 'POST /api/tenant-module-plans';
const APPLIES = 'POST /api/tenant-module-applies';

const applied = () =>
  jsonApi(201, {
    data: {
      type: 'tenant-module-applies',
      id: APPLY_ID,
      attributes: { operation: 'install', planDigest: DIGEST },
      relationships: { tenantModule: { data: { type: 'tenant-modules', id: INSTALL_ID } } },
    },
  });

function setup(api: Record<string, (request: ApiRequest) => Response>, props: Record<string, unknown> = {}) {
  return renderBlock(
    ModulePlan,
    { operation: 'install', version: VERSION_ID, routes: { done: ROUTES.detail, list: ROUTES.list }, ...props },
    {
      rows: MODULE_ROWS,
      system: MODULE_ADMIN,
      api: {
        [`GET /api/module-versions/${VERSION_ID}`]: () => jsonApi(200, { data: versionResource() }),
        [`GET /api/tenant-modules/${INSTALL_ID}`]: () => jsonApi(200, { data: installResource() }),
        ...api,
      },
    },
  );
}

async function openConsent(user: ReturnType<typeof setup>['user']) {
  await user.click(await screen.findByTestId('module-plan-review'));
  return within(await screen.findByTestId('consent-dialog'));
}

describe('kn.module-plan (kn-dev spec p4/09 C9)', () => {
  it('renders every section of an Annex B plan', async () => {
    const view = setup({ [PLANS]: () => jsonApi(200, planDocument()) });
    const summary = await screen.findByTestId('module-plan-summary');
    await waitFor(() => expect(summary).toHaveTextContent('Billing'));
    expect(summary).toHaveTextContent('acc-billing');
    expect(summary).toHaveTextContent('1.0.0');
    expect(summary).toHaveTextContent('https://billing.example.com');
    expect(summary).toHaveTextContent('Acme');
    expect(screen.getByTestId('module-plan-warning-ADOPTED')).toHaveTextContent('customers');
    expect(screen.getByTestId('module-plan-grants')).toHaveTextContent('API_ACCESS');
    expect(screen.getByTestId('module-plan-grants')).toHaveTextContent('invoices');
    expect(screen.getByTestId('module-plan-grants')).toHaveTextContent('read, create');
    expect(screen.getByTestId('module-plan-grants')).toHaveTextContent('invoices.total');
    expect(screen.getByTestId('module-plan-capabilities')).toHaveTextContent('charge');
    expect(screen.getByTestId('module-plan-capabilities')).toHaveTextContent('Writable by guests');
    expect(screen.getByTestId('module-plan-egress')).toHaveTextContent('api.stripe.com:443');
    expect(screen.getByTestId('module-plan-credentials')).toHaveTextContent('Not set up');
    expect(screen.getByTestId('module-plan-requires')).toHaveTextContent('notify.send');
    expect(screen.getByTestId('module-plan-requires')).toHaveTextContent('Not available');
    expect(screen.getByTestId('module-plan-routes')).toHaveTextContent('/modules/acc-billing/webhooks/stripe');
    expect(screen.getByTestId('module-plan-routes')).toHaveTextContent('Public');
    expect(screen.getByTestId('module-plan-ui')).toHaveTextContent('same-origin');
    expect(screen.getByTestId('module-plan-widened')).toHaveTextContent('api.stripe.com:443');
    expect(screen.getByTestId('module-plan-settings')).toHaveTextContent('greeting');
    expect(screen.getByTestId('module-plan-package')).toHaveTextContent('invoices');
    expect(screen.getByTestId('module-plan-package')).toHaveTextContent('Records not visible to you');
    expect(screen.getByTestId('module-plan-package')).toHaveTextContent('has-data');
    expect(screen.getByTestId('module-plan-package')).toHaveTextContent('These collections keep their records.');
    expect(screen.getByTestId('module-plan-destructive')).toHaveTextContent('old_invoices');
    expect(screen.queryByTestId('module-plan-blockers')).toBeNull();
    // The plan was asked for the block's operation and version, and nothing was applied.
    const sent = view.requests.find((request) => request.path === '/api/tenant-module-plans');
    expect(sent?.body).toEqual({
      data: {
        type: 'tenant-module-plans',
        attributes: { operation: 'install' },
        relationships: { moduleVersion: { data: { type: 'module-versions', id: VERSION_ID } } },
      },
    });
    expect(view.requests.some((request) => request.path === '/api/tenant-module-applies')).toBe(false);
  });

  it('shows disclosures verbatim', async () => {
    setup({ [PLANS]: () => jsonApi(200, planDocument()) });
    expect(await screen.findByTestId('module-plan-ui')).toHaveTextContent(UI_DISCLOSURE);
    expect(screen.getByTestId('module-plan-capabilities')).toHaveTextContent(
      'This hook runs before every invoice is created.',
    );
    expect(screen.getByTestId('module-plan-routes')).toHaveTextContent(
      'Anyone can call this route without signing in.',
    );
  });

  it('an empty plan offers no apply', async () => {
    setup({ [PLANS]: () => jsonApi(200, planDocument({ empty: true, destructive: [] })) });
    expect(await screen.findByTestId('module-plan-empty')).toBeVisible();
    expect(screen.queryByTestId('module-plan-review')).toBeNull();
  });

  it('the uninstall switch re-plans', async () => {
    const view = setup(
      {
        [PLANS]: (request) => {
          const attributes = (request.body as { data: { attributes: { removeData?: boolean } } }).data.attributes;
          return jsonApi(
            200,
            planDocument({
              operation: 'uninstall',
              fromVersion: '1.0.0',
              toVersion: null,
              consent: null,
              digest: attributes.removeData === true ? OTHER_DIGEST : DIGEST,
              destructive: attributes.removeData === true ? [{ type: 'collections', key: 'invoices' }] : [],
            }),
          );
        },
      },
      { operation: 'uninstall', version: undefined, install: INSTALL_ID },
    );
    await screen.findByTestId('module-plan-package');
    expect(screen.queryByTestId('module-plan-destructive')).toBeNull();
    await view.user.click(screen.getByTestId('module-plan-remove-data'));
    expect(await screen.findByTestId('module-plan-destructive')).toHaveTextContent('invoices');
    const plans = view.requests.filter((request) => request.path === '/api/tenant-module-plans');
    expect(plans.map((request) => (request.body as { data: { attributes: unknown } }).data.attributes)).toEqual([
      { operation: 'uninstall', removeData: false },
      { operation: 'uninstall', removeData: true },
    ]);
    expect((plans.at(-1) as ApiRequest).body).toMatchObject({
      data: {
        relationships: {
          tenantModule: { data: { type: 'tenant-modules', id: INSTALL_ID } },
        },
      },
    });
  });
});

describe('kn.module-plan: consent (kn-dev spec p4/09 C10)', () => {
  it('consent starts unchecked and resets on a new plan', async () => {
    let digest = DIGEST;
    const view = setup({
      [PLANS]: () => jsonApi(200, planDocument({ digest, destructive: [] })),
      [APPLIES]: () => {
        digest = OTHER_DIGEST;
        return jsonApi(409, errorDocument(409, 'PLAN_STALE', 'The plan no longer matches the tenant'));
      },
    });
    let dialog = await openConsent(view.user);
    expect(dialog.getByTestId('consent-target')).toHaveTextContent('Billing (acc-billing) 1.0.0');
    expect(dialog.getByTestId('consent-accept')).not.toBeChecked();
    expect(dialog.getByTestId('consent-confirm')).toBeDisabled();
    await view.user.click(dialog.getByTestId('consent-accept'));
    expect(dialog.getByTestId('consent-confirm')).toBeEnabled();
    await view.user.click(dialog.getByTestId('consent-confirm'));
    await screen.findByTestId('module-plan-changed');
    dialog = await openConsent(view.user);
    expect(dialog.getByTestId('consent-accept')).not.toBeChecked();
    expect(dialog.getByTestId('consent-confirm')).toBeDisabled();
  });

  it("apply sends the plan's digest once", async () => {
    const view = setup({
      [PLANS]: () => jsonApi(200, planDocument()),
      [APPLIES]: applied,
    });
    const dialog = await openConsent(view.user);
    // A destructive plan also needs its own tick.
    await view.user.click(dialog.getByTestId('consent-accept'));
    expect(dialog.getByTestId('consent-confirm')).toBeDisabled();
    await view.user.click(dialog.getByTestId('consent-allow-destructive'));
    await view.user.dblClick(dialog.getByTestId('consent-confirm'));
    await waitFor(() => expect(view.router.state.location.pathname).toBe(`/setup/modules/${INSTALL_ID}`));
    const applies = view.requests.filter((request) => request.path === '/api/tenant-module-applies');
    expect(applies).toHaveLength(1);
    expect(applies[0]?.body).toEqual({
      data: {
        type: 'tenant-module-applies',
        attributes: { operation: 'install', planDigest: DIGEST, allowDestructive: true },
        relationships: { moduleVersion: { data: { type: 'module-versions', id: VERSION_ID } } },
      },
    });
  });

  it('PLAN_STALE re-plans and shows the notice', async () => {
    let digest = DIGEST;
    const view = setup({
      [PLANS]: () => jsonApi(200, planDocument({ digest, destructive: [] })),
      [APPLIES]: () => {
        digest = OTHER_DIGEST;
        return jsonApi(409, errorDocument(409, 'PLAN_STALE', 'The plan no longer matches the tenant'));
      },
    });
    const dialog = await openConsent(view.user);
    await view.user.click(dialog.getByTestId('consent-accept'));
    await view.user.click(dialog.getByTestId('consent-confirm'));
    expect(await screen.findByTestId('module-plan-changed')).toBeVisible();
    await waitFor(() => expect(screen.queryByTestId('consent-dialog')).toBeNull());
    await waitFor(() =>
      expect(view.requests.filter((request) => request.path === '/api/tenant-module-plans')).toHaveLength(2),
    );
    expect(view.router.state.location.pathname).toBe('/');
  });

  it('PLAN_BLOCKED and DESTRUCTIVE_NOT_ALLOWED show their meta', async () => {
    const answers = [
      () =>
        jsonApi(
          409,
          errorDocument(409, 'DESTRUCTIVE_NOT_ALLOWED', 'The plan has destructive steps', {
            meta: { steps: [{ type: 'collections', key: 'ledger' }] },
          }),
        ),
      () =>
        jsonApi(
          409,
          errorDocument(409, 'PLAN_BLOCKED', 'The plan holds a blocked step', {
            meta: { blockers: [{ code: 'PERMISSION_NOT_GRANTABLE', detail: 'MANAGE_MODULES cannot be granted' }] },
          }),
        ),
    ];
    const view = setup({
      [PLANS]: () => jsonApi(200, planDocument({ destructive: [] })),
      [APPLIES]: () => (answers.shift() as () => Response)(),
    });
    const dialog = await openConsent(view.user);
    await view.user.click(dialog.getByTestId('consent-accept'));
    await view.user.click(dialog.getByTestId('consent-confirm'));
    expect(await dialog.findByTestId('consent-error')).toHaveTextContent('The plan has destructive steps');
    expect(screen.getByTestId('module-plan-destructive')).toHaveTextContent('ledger');
    await view.user.click(dialog.getByTestId('consent-allow-destructive'));
    await view.user.click(dialog.getByTestId('consent-confirm'));
    expect(await screen.findByTestId('module-plan-blocker-PERMISSION_NOT_GRANTABLE')).toHaveTextContent(
      'MANAGE_MODULES cannot be granted',
    );
    await waitFor(() => expect(screen.queryByTestId('consent-dialog')).toBeNull());
    expect(screen.getByTestId('module-plan-review')).toBeDisabled();
  });
});
