import { mkdtempSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { describe, expect, it } from 'vitest';

import { jsonApi } from '../../testing/fakes.ts';
import { reportsWorld } from '../../testing/reports.ts';
import { cli } from '../../testing/seed.ts';
import { bodyOf, errorOf } from '../../testing/world.ts';

const DEFINITION = { schemaVersion: 1, datasets: [] };
const ERROR = { pointer: '/datasets', code: 'REPORT_SHAPE', severity: 'error', detail: 'Too few.', hint: 'Add one.' };
const WARNING = { pointer: '', code: 'REPORT_FIELD_UNAVAILABLE', severity: 'warning', detail: 'No such field.' };

function file(content: unknown): string {
  const target = path.join(mkdtempSync(path.join(tmpdir(), 'kn-cli-check-')), 'report.json');
  writeFileSync(target, typeof content === 'string' ? content : JSON.stringify(content));
  return target;
}

describe('reports check (kn-dev spec p11/07 R21)', () => {
  it('a line per problem; an error is exit 1, a warning alone 0', async () => {
    const { rt, state } = await reportsWorld({ problems: [ERROR, WARNING] });
    expect(await cli(rt, ['reports', 'check', file(DEFINITION)])).toBe(1);
    expect(rt.captured.out).toBe(
      'error\t/datasets\tREPORT_SHAPE\tToo few. Add one.\nwarning\t-\tREPORT_FIELD_UNAVAILABLE\tNo such field.\n',
    );
    expect(rt.captured.err).toBe('');
    state.problems = [WARNING];
    expect(await cli(rt, ['reports', 'check', file(DEFINITION)])).toBe(0);
    state.problems = [];
    rt.captured.out = '';
    expect(await cli(rt, ['reports', 'check', file(DEFINITION)])).toBe(0);
    expect(rt.captured.out).toBe('no problems\n');
  });

  it('--output json is the document, with the same exit code', async () => {
    const { rt } = await reportsWorld({ problems: [ERROR] });
    expect(await cli(rt, ['reports', 'check', file(DEFINITION), '--output', 'json'])).toBe(1);
    expect(JSON.parse(rt.captured.out).data.attributes.problems).toEqual([ERROR]);
  });

  it('the file is the definition, or an item that has one', async () => {
    const { rt } = await reportsWorld();
    for (const content of [DEFINITION, { name: 'pipeline', definition: DEFINITION }]) {
      expect(await cli(rt, ['reports', 'check', file(content)])).toBe(0);
      expect(bodyOf(rt, 'POST', '/api/report-checks')).toEqual({
        data: { type: 'report-checks', attributes: { definition: DEFINITION } },
      });
    }
  });

  it('a file that is not there, no JSON or no definition is exit 2 and sends nothing', async () => {
    const { rt } = await reportsWorld();
    for (const bad of ['/nonexistent/report.json', file('{'), file([]), file({ definition: null })]) {
      expect(await cli(rt, ['reports', 'check', bad]), bad).toBe(2);
    }
    expect(rt.requests).toEqual([]);
  });

  it('without CREATE_REPORTS it is exit 1', async () => {
    const { rt, fake } = await reportsWorld();
    fake.answers.set('POST /api/report-checks', () =>
      jsonApi({ errors: [{ status: '403', code: 'FORBIDDEN', detail: 'Forbidden' }] }, 403),
    );
    expect(await cli(rt, ['reports', 'check', file(DEFINITION)])).toBe(1);
    expect(errorOf(rt).code).toBe('FORBIDDEN');
  });
});
