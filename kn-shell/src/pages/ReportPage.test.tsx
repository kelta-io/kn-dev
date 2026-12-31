// Route `core.app.report` (kn-dev spec p11/02 R34): the seeded route opens the core's report page,
// with the address's `p.` parameters as the report's.
import { fireEvent, screen, waitFor } from '@testing-library/react';
import { beforeAll, describe, expect, it } from 'vitest';
import type { UiRouteRow } from '../boot/loads.ts';
import { type ApiHandler, apiError, jsonApi, list, renderShell, SEED_ROUTES } from '../testing/shell.tsx';

const ID = 'rpt_1';

/** kn-core's seeded row. */
const ROUTE: UiRouteRow = {
  id: 'core.app.report',
  name: 'core.app.report',
  path: '/app/reports/:id',
  area: 'app',
  chrome: 'app',
  target: { kind: 'component', ref: 'kn.report-page', params: { id: { $route: 'id' } } },
  title: 'Report',
  description: null,
  icon: 'chart-column',
  permissions: [],
  setupCategory: null,
  enabled: true,
  sortOrder: 0,
};
/** kn-core's seeded row of a draft's page (kn-dev spec p11/03 R41). */
const DRAFT_ROUTE: UiRouteRow = {
  ...ROUTE,
  id: 'core.app.report-draft',
  name: 'core.app.report-draft',
  path: '/app/report-drafts/:id',
  target: { kind: 'component', ref: 'kn.report-page', params: { draft: { $route: 'id' } } },
  title: 'Draft report',
};
const rows = [...SEED_ROUTES, ROUTE, DRAFT_ROUTE];

const REPORT = {
  data: {
    type: 'reports',
    id: ID,
    attributes: {
      name: 'sales',
      displayName: 'Sales',
      description: null,
      ownerId: null,
      ownerName: null,
      visibility: 'workspace',
      definition: null,
      page: {
        title: 'Sales',
        parameters: [
          {
            key: 'stage',
            type: 'choice',
            label: 'Stage',
            required: false,
            multiple: false,
            default: null,
            options: [
              { value: 'open', label: 'Open' },
              { value: 'won', label: 'Won' },
            ],
          },
        ],
        datasets: [{ key: 'deals', title: 'Deals', kind: 'groups', status: 'ok', source: 'deals', drill: false }],
        layout: { schemaVersion: 1, state: {}, sources: {}, actions: {}, nodes: [] },
        actions: ['copy'],
      },
    },
    relationships: { folder: { data: null } },
  },
};

const RUN = {
  data: {
    type: 'report-runs',
    id: 'run1',
    attributes: { mode: 'live', status: 'completed' },
    relationships: { result: { data: { type: 'report-results', id: 'run1' } } },
  },
  included: [
    {
      type: 'report-results',
      id: 'run1',
      attributes: { ranAt: '2026-03-31T12:00:00Z', timeZone: 'UTC', parameters: { stage: 'won' }, datasets: [] },
    },
  ],
};

const API: Readonly<Record<string, ApiHandler>> = {
  [`GET /api/reports/${ID}`]: () => jsonApi(200, REPORT),
  'GET /api/report-runs': () => list([], '/api/report-runs'),
  'POST /api/report-runs': () => jsonApi(201, RUN),
};

beforeAll(async () => {
  await import('./ReportPage.tsx');
});

describe('the report page', () => {
  it('opens at its route and runs with the address’s choices', async () => {
    const { requests } = renderShell(`/app/reports/${ID}?p.stage=won`, { rows, api: API });
    expect(await screen.findByRole('heading', { level: 1, name: 'Sales' })).toBeInTheDocument();
    await waitFor(() => expect(requests.filter((request) => request.method === 'POST')).toHaveLength(1));
    const run = requests.find((request) => request.method === 'POST');
    expect(run?.path).toBe('/api/report-runs');
    expect(JSON.stringify(run)).toContain('"stage":"won"');
  });

  it('a report the caller may not open is not found', async () => {
    renderShell(`/app/reports/${ID}`, {
      rows,
      api: { ...API, [`GET /api/reports/${ID}`]: () => apiError(404, 'NOT_FOUND') },
    });
    expect(await screen.findByTestId('view-not-found')).toBeInTheDocument();
  });

  it('a draft opens at its own route and takes a question', async () => {
    const draft = (id: string, attributes: Record<string, unknown>) => ({
      data: {
        type: 'report-drafts',
        id,
        attributes: { question: 'Sales by stage', createdAt: '2026-03-31T12:00:00Z', ...attributes },
        relationships: { report: { data: null }, previous: { data: null } },
      },
    });
    const { requests, router } = renderShell('/app/report-drafts/d1', {
      rows,
      api: {
        'GET /api/report-drafts/d1': () => jsonApi(200, draft('d1', { status: 'failed', reason: 'NOT_UNDERSTOOD' })),
        'GET /api/report-drafts/d2': () => jsonApi(200, draft('d2', { status: 'queued' })),
        'POST /api/report-drafts': () => jsonApi(202, draft('d2', { status: 'queued' })),
      },
    });
    expect(await screen.findByTestId('kn-report-draft-message')).toHaveAttribute('data-tone', 'danger');
    fireEvent.change(screen.getByTestId('kn-report-ask-input'), { target: { value: 'By region' } });
    fireEvent.click(screen.getByTestId('kn-report-ask-submit'));
    await waitFor(() => expect(screen.getByTestId('kn-report-draft')).toHaveAttribute('data-status', 'queued'));
    expect(router.state.location.pathname).toMatch(/\/app\/report-drafts\/d2$/);
    const asked = requests.find((request) => request.method === 'POST');
    expect(asked?.body).toMatchObject({
      data: { relationships: { previous: { data: { type: 'report-drafts', id: 'd1' } } } },
    });
  });
});
