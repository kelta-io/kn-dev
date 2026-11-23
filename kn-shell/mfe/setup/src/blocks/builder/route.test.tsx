// The view builder on its setup route (kn-dev spec p2/41 D10). While a replica's authorization
// converges, its view checks answer `503` and its watches `view.unavailable` for a moment: the
// builder, with its draft, its diagnostics and its selection, stays mounted while it re-admits.
import { act, screen, waitFor, within } from '@testing-library/react';
import { describe, expect, it } from 'vitest';
import { apiError, jsonApi, list, liveWatches, viewRender } from '../../../../../src/testing/shell.tsx';
import { renderSetup, SETUP_CHROME_DEFINITION } from '../../testing.tsx';

const block = (id: string, type: string, props: Record<string, unknown> = {}, children: unknown[] = []) => ({
  kind: 'component',
  id,
  type,
  componentVersion: '1.0.0',
  props,
  slots: children.length === 0 ? {} : { children },
  events: {},
});

/** core's seeded `core.views.edit` (kn-core `metadata/system/records/ui-views.json`). */
const BUILDER_VIEW = {
  schemaVersion: 1,
  state: {},
  sources: {},
  actions: {},
  nodes: [
    block('builder', 'kn.view-builder', { view: { $route: 'name' }, openRoute: 'core.app.views' }, [
      block('palette', 'kn.builder-palette'),
      block('canvas', 'kn.builder-canvas'),
      block('inspector', 'kn.builder-inspector'),
      block('diagnostics', 'kn.builder-diagnostics'),
    ]),
  ],
};

/** The edited view: a heading bound to state it does not declare, as the gate's case has it. */
const EDITED = {
  type: 'ui-views',
  id: 'v1',
  attributes: {
    name: 'accounts',
    displayName: 'Accounts',
    area: 'app',
    published: false,
    definition: {
      schemaVersion: 1,
      state: {},
      sources: {},
      actions: {},
      nodes: [block('heading', 'kn.heading', { title: { $state: 'missing' } })],
    },
  },
};

const DIAGNOSTIC = {
  severity: 'warning',
  code: 'UNRESOLVED_REFERENCE',
  pointer: '/nodes/0/props/title',
  message: 'state.missing is not declared',
};

describe('the view builder on its setup route', () => {
  it('renders a bundled Setup block in Design and Preview', async () => {
    const view = {
      ...EDITED,
      attributes: {
        ...EDITED.attributes,
        name: 'core.quotas',
        area: 'setup',
        definition: { ...EDITED.attributes.definition, nodes: [block('quotas', 'kn.quotas')] },
      },
    };
    const { user } = renderSetup('/views/core.quotas/edit', {
      api: {
        'GET /api/ui-views/core.views.edit/render': () => viewRender('core.views.edit', 'setup', BUILDER_VIEW),
        'GET /api/ui-views': () => list([view], '/api/ui-views'),
        'GET /api/ui-views/v1': () => jsonApi(200, { data: view }, { ETag: '"1"' }),
        'GET /api/components': () => list([], '/api/components'),
        'GET /api/admin/settings': () => list([], '/api/admin/settings'),
        'GET /api/admin/setting-values': () => list([], '/api/admin/setting-values'),
      },
    });
    const quotas = await screen.findByTestId('quotas');
    await within(quotas).findByTestId('empty-state');
    await user.click(quotas);
    expect(screen.getByTestId('builder-inspector')).toBeInTheDocument();
    await user.click(screen.getByTestId('builder-preview'));
    expect(screen.getByTestId('quotas')).toBe(quotas);
    expect(within(quotas).getByTestId('empty-state')).toBeVisible();
  });

  it('a converging 503 keeps the builder mounted: its diagnostics and selection stay', async () => {
    const watches = liveWatches();
    const reads = { busy: false, refused: 0, answered: 0 };
    const render = (name: string) => () => {
      if (reads.busy) {
        reads.refused += 1;
        return apiError(503, 'AUTHZ_CONVERGING');
      }
      reads.answered += 1;
      return viewRender(name, 'setup', name === 'core.views.edit' ? BUILDER_VIEW : SETUP_CHROME_DEFINITION);
    };
    const { user, requests } = renderSetup('/views/accounts/edit', {
      wrap: watches.wrap,
      api: {
        'GET /api/ui-views/core.chrome.setup/render': render('core.chrome.setup'),
        'GET /api/ui-views/core.views.edit/render': render('core.views.edit'),
        'GET /api/ui-views': () => list([EDITED], '/api/ui-views'),
        'GET /api/ui-views/v1': () => jsonApi(200, { data: EDITED }, { ETag: '"1"' }),
        'GET /api/components': () => list([], '/api/components'),
        'POST /api/ui-view-validations': () =>
          jsonApi(200, { data: { type: 'view-validations', id: 'c', attributes: { diagnostics: [DIAGNOSTIC] } } }),
      },
    });
    const diagnostics = await screen.findByTestId('builder-diagnostics');
    const issue = await within(diagnostics).findByRole('button');
    await user.click(issue);
    const node = screen.getByTestId('builder-node-heading');
    expect(node).toHaveAttribute('aria-current', 'true');
    await waitFor(() => expect(watches.watched()).toEqual(['core.chrome.setup', 'core.views.edit']));
    const validations = () => requests.filter((request) => request.path === '/api/ui-view-validations').length;
    const checked = validations();

    // The replica converges: the watches answer `view.unavailable`, and each view check a 503.
    reads.busy = true;
    act(() => watches.unavailable());

    await waitFor(() => expect(reads.refused).toBeGreaterThan(4), { timeout: 8_000 });
    expect(screen.getByTestId('builder-diagnostics')).toBe(diagnostics);
    expect(screen.getByTestId('builder-node-heading')).toBe(node);

    // It converged: the next check answers 200, and nothing was mounted again.
    const before = reads.answered;
    reads.busy = false;
    await waitFor(() => expect(reads.answered).toBeGreaterThan(before), { timeout: 8_000 });
    await waitFor(() => expect(watches.watched()).toEqual(['core.chrome.setup', 'core.views.edit']));
    expect(screen.getByTestId('builder-diagnostics')).toBe(diagnostics);
    expect(within(diagnostics).getByRole('button')).toBe(issue);
    expect(node).toHaveAttribute('aria-current', 'true');
    // A builder mounted again would load the row and ask for a check again.
    expect(validations()).toBe(checked);
  }, 20_000);
});
