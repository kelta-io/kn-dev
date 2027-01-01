import { describe, expect, it } from 'vitest';

import { jsonApi } from '../../testing/fakes.ts';
import {
  type FakeReport,
  type FakeReports,
  groupTable,
  ME,
  notFound,
  REPORT,
  reportId,
  reportsWorld,
} from '../../testing/reports.ts';
import { cli } from '../../testing/seed.ts';
import { bodyOf, errorOf, sent } from '../../testing/world.ts';

const NAMED = (owner: string | null, n: number): FakeReport => ({ id: reportId(n), name: 'pipeline', owner });

/** The report a run asked for. */
function ran(rt: Parameters<typeof bodyOf>[0]): string {
  const body = bodyOf(rt, 'POST', '/api/report-runs') as {
    data: { relationships: { report: { data: { id: string } } } };
  };
  return body.data.relationships.report.data.id;
}

function asked(rt: Parameters<typeof bodyOf>[0]): Record<string, unknown> {
  return (bodyOf(rt, 'POST', '/api/report-runs') as { data: { attributes: Record<string, unknown> } }).data.attributes;
}

describe('which report a name is (kn-dev spec p11/07 R21)', () => {
  it("one's own, else the workspace's, else one shared", async () => {
    for (const [owners, n] of [
      [['u2', null, ME], 3],
      [['u2', null, 'u3'], 2],
      [['u2'], 1],
    ] as const) {
      const { rt } = await reportsWorld({ reports: owners.map((owner, i) => NAMED(owner, i + 1)) });
      expect(await cli(rt, ['reports', 'run', 'pipeline'])).toBe(0);
      expect(ran(rt)).toBe(reportId(n));
    }
  });

  it('two shared ones are exit 2 with their ids, and an id is taken as it is', async () => {
    const { rt } = await reportsWorld({ reports: [NAMED('u2', 1), NAMED('u3', 2)] });
    expect(await cli(rt, ['reports', 'run', 'pipeline'])).toBe(2);
    expect(errorOf(rt).code).toBe('INVALID_ARGUMENTS');
    expect(errorOf(rt).detail).toContain(`${reportId(1)}, ${reportId(2)}`);
    expect(sent(rt).some((r) => r.startsWith('POST'))).toBe(false);
    rt.requests.length = 0;
    expect(await cli(rt, ['reports', 'run', reportId(2)])).toBe(0);
    expect(sent(rt)).toEqual([`GET /api/reports/${reportId(2)}`, 'POST /api/report-runs']);
  });

  it('a match on a later page counts', async () => {
    const { rt, fake } = await reportsWorld({ reports: [NAMED('u2', 1), NAMED('u3', 2), NAMED(ME, 3)] });
    fake.pageSize = 1;
    expect(await cli(rt, ['reports', 'run', 'pipeline'])).toBe(0);
    expect(ran(rt)).toBe(reportId(3));
  });

  it('none is exit 4, by name and by id', async () => {
    const { rt, fake } = await reportsWorld();
    expect(await cli(rt, ['reports', 'run', 'nothing'])).toBe(4);
    expect(errorOf(rt).code).toBe('REPORT_NOT_FOUND');
    fake.answers.set(`GET /api/reports/${reportId(9)}`, notFound);
    expect(await cli(rt, ['reports', 'run', reportId(9)])).toBe(4);
    expect(errorOf(rt).code).toBe('NOT_FOUND');
  });
});

const PARAMETER = { required: false, multiple: false, default: null, label: 'x' };
const CHOICES: FakeReports['page'] = {
  title: 'Pipeline',
  datasets: [
    { key: 'won', title: 'Won by region' },
    { key: 'open', title: 'Open' },
  ],
  parameters: [
    { ...PARAMETER, key: 'period', type: 'dateRange' },
    { ...PARAMETER, key: 'since', type: 'date' },
    { ...PARAMETER, key: 'least', type: 'number' },
    { ...PARAMETER, key: 'closed', type: 'boolean' },
    { ...PARAMETER, key: 'region', type: 'choice', multiple: true },
    { ...PARAMETER, key: 'word', type: 'text' },
  ],
};

function params(...values: string[]): string[] {
  return ['reports', 'run', REPORT, ...values.flatMap((value) => ['--param', value])];
}

describe('reports run --param (kn-dev spec p11/07 R21)', () => {
  it("values by the report's own types", async () => {
    const { rt } = await reportsWorld({ page: CHOICES });
    expect(
      await cli(
        rt,
        params(
          'period=last-month',
          'since=2026-01-31',
          'least=0.10',
          'closed=false',
          'region=north',
          'region=south,east',
          'word=a=b',
        ),
      ),
    ).toBe(0);
    expect(asked(rt)).toEqual({
      mode: 'live',
      timeZone: 'Europe/Berlin',
      parameters: {
        period: { preset: 'last-month' },
        since: '2026-01-31',
        least: '0.10',
        closed: false,
        region: ['north', 'south,east'],
        word: 'a=b',
      },
    });
    expect(await cli(rt, params('period=2026-01-01..2026-02-01', 'region=north', 'word=null'))).toBe(0);
    expect(asked(rt).parameters).toEqual({
      period: { from: '2026-01-01', to: '2026-02-01' },
      region: ['north'],
      word: null,
    });
  });

  it('an unknown key names the known ones', async () => {
    const { rt } = await reportsWorld({ page: CHOICES });
    expect(await cli(rt, params('perod=7d'))).toBe(2);
    expect(errorOf(rt).detail).toContain('period, since, least, closed, region, word');
    expect(sent(rt).some((r) => r.startsWith('POST'))).toBe(false);
  });

  it('a value of another form is INVALID_VALUE', async () => {
    const { rt } = await reportsWorld({ page: CHOICES });
    for (const bad of [
      'period=2026-01-01',
      'period=2026-01-01..',
      'period=2026-01-01..soon',
      'period=Last Month',
      'since=31.01.2026',
      'since=2026-13-01',
      'least=many',
      'closed=yes',
    ]) {
      expect(await cli(rt, params(bad)), bad).toBe(2);
      expect(errorOf(rt).code, bad).toBe('INVALID_VALUE');
    }
  });

  it('a single value given twice, and a missing required one, are exit 2', async () => {
    const { rt, state } = await reportsWorld({ page: CHOICES });
    expect(await cli(rt, params('word=a', 'word=b'))).toBe(2);
    state.page = { ...CHOICES, parameters: [{ ...PARAMETER, key: 'since', type: 'date', required: true }] };
    for (const argv of [params(), params('since=null')]) {
      expect(await cli(rt, argv)).toBe(2);
      expect(errorOf(rt).detail).toContain('--param since=<date>');
    }
    state.page = {
      ...CHOICES,
      parameters: [{ ...PARAMETER, key: 'least', type: 'number', required: true, default: 0 }],
    };
    expect(await cli(rt, params())).toBe(0);
  });
});

describe('reports run (kn-dev spec p11/07 R21, K5)', () => {
  it('a table, or the result as JSON', async () => {
    const { rt } = await reportsWorld();
    expect(await cli(rt, ['reports', 'run', 'pipeline'])).toBe(0);
    expect(rt.captured.out).toBe('Region\tAmount\nNorth\t12.50 USD\nTotal\t-\n');
    expect(rt.captured.err).toBe('');
    rt.captured.out = '';
    expect(await cli(rt, ['reports', 'run', 'pipeline', '--output', 'json'])).toBe(0);
    expect(JSON.parse(rt.captured.out)).toEqual({
      ranAt: '2026-12-30T10:00:00Z',
      timeZone: 'Europe/Berlin',
      parameters: {},
      datasets: [groupTable()],
    });
  });

  it('--dataset runs one; an unknown one names the known', async () => {
    const { rt } = await reportsWorld({ page: CHOICES });
    expect(await cli(rt, ['reports', 'run', REPORT, '--dataset', 'won'])).toBe(0);
    expect(asked(rt).datasets).toEqual(['won']);
    expect(await cli(rt, ['reports', 'run', REPORT, '--dataset', 'lost'])).toBe(2);
    expect(errorOf(rt).detail).toContain('won, open');
  });

  it('a data set that did not run is said on stderr; exit 1 only when none ran', async () => {
    const open = { key: 'open', title: 'Open', kind: 'groups', status: 'tooLarge', meta: { limit: 5000 } };
    const { rt, state } = await reportsWorld({ datasets: [groupTable(), open] });
    expect(await cli(rt, ['reports', 'run', REPORT])).toBe(0);
    expect(rt.captured.err).toBe('warning: Open is not shown: it has more groups than the 5000 it may have.\n');
    state.datasets = [open, { key: 'mine', kind: 'records', status: 'noAccess' }];
    rt.captured.out = '';
    expect(await cli(rt, ['reports', 'run', REPORT])).toBe(1);
    expect(rt.captured.out).toBe('');
    expect(rt.captured.err).toContain('mine is not shown: you have no access');
    expect(await cli(rt, ['reports', 'run', REPORT, '--output', 'json'])).toBe(1);
    expect(JSON.parse(rt.captured.out).datasets).toHaveLength(2);
  });

  it("the server's refusals keep their exit codes", async () => {
    for (const [status, code, exit] of [
      [422, 'REPORT_INVALID', 1],
      [403, 'FORBIDDEN', 1],
      [429, 'REPORT_BUSY', 5],
    ] as const) {
      const { rt, fake } = await reportsWorld();
      fake.answers.set('POST /api/report-runs', () =>
        jsonApi({ errors: [{ status: String(status), code, detail: code }] }, status),
      );
      expect(await cli(rt, ['reports', 'run', REPORT])).toBe(exit);
      expect(errorOf(rt).code).toBe(code);
    }
  });

  it('a run with no result, or a report with no page, is INVALID_RESPONSE', async () => {
    const { rt, fake } = await reportsWorld();
    fake.answers.set('POST /api/report-runs', () => jsonApi({ data: { type: 'report-runs', id: 'run-1' } }, 201));
    expect(await cli(rt, ['reports', 'run', REPORT])).toBe(1);
    expect(errorOf(rt).code).toBe('INVALID_RESPONSE');
    fake.answers.set(`GET /api/reports/${REPORT}`, () => jsonApi({ data: { type: 'reports', id: REPORT } }));
    expect(await cli(rt, ['reports', 'run', REPORT])).toBe(1);
    expect(errorOf(rt).detail).toContain('no page');
  });
});
