import { describe, expect, it } from 'vitest';
import { type FakeReport, FOLDER, ME, reportId, reportsWorld } from '../../testing/reports.ts';
import { cli } from '../../testing/seed.ts';
import { errorOf, sent } from '../../testing/world.ts';

const REPORTS: FakeReport[] = [
  { id: reportId(1), name: 'mine', owner: ME, folder: FOLDER, lastRunAt: '2026-12-30T10:00:00Z' },
  { id: reportId(2), name: 'ours', owner: null },
  { id: reportId(3), name: 'theirs', owner: 'u2' },
];

describe('reports list (kn-dev spec p11/07 R21)', () => {
  it('title, name, whose, folder and last run', async () => {
    const { rt } = await reportsWorld({ reports: REPORTS });
    expect(await cli(rt, ['reports', 'list'])).toBe(0);
    expect(rt.captured.out).toBe(
      [
        'title\tname\twhose\tfolder\tlast run',
        'The mine\tmine\tPerson u1\tsales\t2026-12-30T10:00:00Z',
        'The ours\tours\tworkspace\t-\t-',
        'The theirs\ttheirs\tPerson u2\t-\t-',
        '',
      ].join('\n'),
    );
  });

  it('a page at a time, and --all reads them all', async () => {
    const { rt, fake } = await reportsWorld({ reports: REPORTS });
    fake.pageSize = 2;
    expect(await cli(rt, ['reports', 'list'])).toBe(0);
    expect(rt.captured.out).toContain('more rows: use --all');
    expect(rt.captured.out).not.toContain('theirs');
    rt.captured.out = '';
    expect(await cli(rt, ['reports', 'list', '--all'])).toBe(0);
    expect(rt.captured.out).toContain('theirs');
    expect(rt.captured.out).toContain('\tsales\t');
  });

  it('--mine and --folder filter on the server', async () => {
    const { rt } = await reportsWorld({ reports: REPORTS });
    expect(await cli(rt, ['reports', 'list', '--mine', '--folder', 'sales', '--output', 'json'])).toBe(0);
    const doc = JSON.parse(rt.captured.out) as { data: Array<{ id: string }> };
    expect(doc.data.map((r) => r.id)).toEqual([reportId(1)]);
    const query = new URL(rt.requests.at(-1)?.url ?? '').searchParams;
    expect(query.get('filter[ownerId][eq]')).toBe(ME);
    expect(query.get('filter[folder][eq]')).toBe(FOLDER);
  });

  it('a folder by its id is not looked up; one that is not there is exit 4', async () => {
    const { rt } = await reportsWorld({ reports: REPORTS });
    expect(await cli(rt, ['reports', 'list', '--folder', FOLDER])).toBe(0);
    expect(sent(rt)).toHaveLength(1);
    expect(await cli(rt, ['reports', 'list', '--folder', 'nothing'])).toBe(4);
    expect(errorOf(rt).code).toBe('REPORT_FOLDER_NOT_FOUND');
  });

  it('a bad page size is exit 2 and sends nothing', async () => {
    const { rt } = await reportsWorld();
    expect(await cli(rt, ['reports', 'list', '--size', '0'])).toBe(2);
    expect(rt.requests).toEqual([]);
  });
});
