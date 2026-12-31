// Route `core.app.report` (kn-dev spec p11/02 R34): the seeded route opens the core's report page,
// with the address's `p.` parameters as the report's.
import { screen, waitFor } from '@testing-library/react';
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
const rows = [...SEED_ROUTES, ROUTE];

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
});
