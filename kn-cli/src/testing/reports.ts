/**
 * The report routes `kelta reports` calls (kn-dev spec p11/07 R21), on `FakeWorld.answers`: the
 * list with its name, owner and folder filters and next links, a read with its page, a live run, a
 * check, and a file with its content. The signed-in person is `ME`, the id `FakePlatform` answers.
 */
import { jsonApi } from './fakes.ts';
import { type FakeWorld, world } from './world.ts';

export const ME = 'u1';
export const REPORT = 'rpt_0000000000000000000001';
export const FOLDER = 'rpf_0000000000000000000001';
export const FILE = 'rpx_0000000000000000000001';

export interface FakeReport {
  id: string;
  name: string;
  /** A user's id; null is the workspace's. */
  owner: string | null;
  folder?: string;
  lastRunAt?: string;
}

export interface FakeReports {
  reports: FakeReport[];
  page: { title: string; parameters: unknown[]; datasets: Array<{ key: string; title: string }> };
  /** The result's data sets. */
  datasets: unknown[];
  problems: unknown[];
  /** What each read of the file answers in turn; the last repeats. */
  file: Array<Record<string, unknown>>;
  content: () => Response;
}

/** An id of the fake, by its number. */
export function reportId(n: number): string {
  return `rpt_${String(n).padStart(22, '0')}`;
}

export function notFound(): Response {
  return jsonApi({ errors: [{ status: '404', code: 'NOT_FOUND', detail: 'Not found' }] }, 404);
}

/** A group table with one key and one value. */
export function groupTable(extra: Record<string, unknown> = {}): Record<string, unknown> {
  return {
    key: 'won',
    title: 'Won by region',
    kind: 'groups',
    status: 'ok',
    rowKeys: [{ key: 'region', label: 'Region', type: 'picklist' }],
    columnKeys: [],
    values: [{ key: 'sum', label: 'Amount', type: 'money' }],
    rows: [
      { kind: 'group', keys: [{ value: 'north', label: 'North' }] },
      { kind: 'total', keys: [] },
    ],
    columns: [{ kind: 'total', keys: [] }],
    cells: [[[{ value: { amount: '12.50', currency: 'USD' } }]], [[{ value: null }]]],
    hidden: { rows: 0, columns: 0, values: 0 },
    notes: [],
    ...extra,
  };
}

function resource(report: FakeReport) {
  const one = (type: string, id: string | null | undefined) => ({
    data: id === null || id === undefined ? null : { type, id },
  });
  return {
    type: 'reports',
    id: report.id,
    attributes: {
      name: report.name,
      displayName: `The ${report.name}`,
      visibility: report.owner === null ? 'workspace' : 'private',
      ownerName: report.owner === null ? null : `Person ${report.owner}`,
      lastRunAt: report.lastRunAt ?? null,
    },
    relationships: { ownerId: one('users', report.owner), folder: one('report-folders', report.folder) },
  };
}

export function installReports(fake: FakeWorld, state: Partial<FakeReports> = {}): FakeReports {
  const bytes = new TextEncoder().encode('%PDF-1.7 the file');
  const s: FakeReports = {
    reports: [{ id: REPORT, name: 'pipeline', owner: ME }],
    page: { title: 'Pipeline', parameters: [], datasets: [{ key: 'won', title: 'Won by region' }] },
    datasets: [groupTable()],
    problems: [],
    file: [{ status: 'queued' }, { status: 'completed', bytes: bytes.byteLength, name: 'Pipeline 2026-12-30.pdf' }],
    content: () => new Response(bytes, { headers: { 'Content-Type': 'application/pdf' } }),
    ...state,
  };
  fake.answers.set('GET /api/reports', (request) => {
    const url = new URL(request.url);
    const wanted = (field: string) => url.searchParams.get(`filter[${field}][eq]`);
    const found = s.reports.filter(
      (r) =>
        (wanted('name') === null || r.name === wanted('name')) &&
        (wanted('ownerId') === null || r.owner === wanted('ownerId')) &&
        (wanted('folder') === null || r.folder === wanted('folder')),
    );
    const size = fake.pageSize;
    const number = Number(url.searchParams.get('page[number]') ?? '1');
    const next = new URL(url);
    next.searchParams.set('page[number]', String(number + 1));
    return jsonApi({
      data: found.slice((number - 1) * size, number * size).map(resource),
      included: [{ type: 'report-folders', id: FOLDER, attributes: { name: 'sales', displayName: 'Sales' } }],
      links: { next: number * size < found.length ? `${next.pathname}${next.search}` : null },
    });
  });
  for (const report of s.reports) {
    fake.answers.set(`GET /api/reports/${report.id}`, () => {
      const one = resource(report);
      return jsonApi({ data: { ...one, attributes: { ...one.attributes, page: s.page } } });
    });
  }
  fake.answers.set('GET /api/report-folders', (request) =>
    jsonApi({
      data:
        new URL(request.url).searchParams.get('filter[name][eq]') === 'sales'
          ? [{ type: 'report-folders', id: FOLDER, attributes: { name: 'sales' } }]
          : [],
    }),
  );
  fake.answers.set('POST /api/report-runs', () =>
    jsonApi(
      {
        data: { type: 'report-runs', id: 'run-1', attributes: { mode: 'live', status: 'completed' } },
        included: [
          {
            type: 'report-results',
            id: 'run-1',
            attributes: {
              ranAt: '2026-12-30T10:00:00Z',
              timeZone: 'Europe/Berlin',
              parameters: {},
              datasets: s.datasets,
            },
          },
        ],
      },
      201,
    ),
  );
  fake.answers.set('POST /api/report-checks', () =>
    jsonApi(
      {
        data: {
          type: 'report-checks',
          id: 'check-1',
          attributes: {
            valid: !s.problems.some((p) => (p as { severity?: string }).severity === 'error'),
            problems: s.problems,
            datasets: [],
          },
        },
      },
      201,
    ),
  );
  const file = (attributes: Record<string, unknown>) => ({ data: { type: 'report-files', id: FILE, attributes } });
  fake.answers.set('POST /api/report-files', () => jsonApi(file({ status: 'queued' }), 202));
  let reads = 0;
  fake.answers.set(`GET /api/report-files/${FILE}`, () => {
    const answer = s.file[Math.min(reads, s.file.length - 1)] ?? {};
    reads += 1;
    return jsonApi(file(answer));
  });
  fake.answers.set(`GET /api/report-files/${FILE}/content`, () => s.content());
  return s;
}

/** A signed-in runtime whose tenant has `state`'s reports. */
export async function reportsWorld(state: Partial<FakeReports> = {}) {
  const made = await world();
  return { ...made, state: installReports(made.fake, state) };
}
