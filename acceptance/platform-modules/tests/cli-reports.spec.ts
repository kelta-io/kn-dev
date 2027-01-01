/**
 * P11.07 — `kelta reports` (kn-dev spec specs/p11/07-everywhere.md §6: K5, R21), with the binary the
 * stack serves for this runner. Environment: support/api.ts and support/cli.ts.
 */
import { readFileSync, writeFileSync } from 'node:fs';
import path from 'node:path';

import { expect, test } from '@playwright/test';

import { admin, call, resourceOf, show, uniqueName } from '../support/api';
import { configDir, env, firstError, run, type Run } from '../support/cli';
import { dropScratch, scratchCollection, type Scratch } from '../support/mcp';
import { registerSecret } from '../support/run-secrets';
import { forSlice } from '../support/slices';

const dir = configDir();
const cli = (...args: string[]): Promise<Run> =>
  run(['reports', ...args], { dir, env: { KN_BASE_URL: env.baseUrl, KN_API_TOKEN: registerSecret(admin.token ?? '') } });

test.describe('P11.07 kn-cli: reports', forSlice('p11/07'), () => {
  const name = uniqueName('acc-cli-report').replace(/_/g, '-');
  const people = uniqueName('acc_p1107_cli');
  let scratch: Scratch | null = null;
  const definition = {
    schemaVersion: 1,
    parameters: [{ key: 'status', label: 'Status', type: 'choice', options: [{ value: 'ACTIVE', label: 'Active' }, { value: 'INACTIVE', label: 'Inactive' }] }],
    datasets: [{ key: 'people', title: 'People', collection: people, rows: [{ key: 'status', field: 'status' }], values: [{ key: 'n', fn: 'count', label: 'People' }], filter: { all: [{ field: 'status', op: 'eq', value: { param: 'status' } }] } }],
  };
  let id = '';

  test.beforeAll(async ({ request }) => {
    scratch = await scratchCollection(request, admin, people, ['status', 'email']);
    const row = await call(request, admin, 'POST', `/api/${people}`, { data: { type: people, attributes: { status: 'ACTIVE' } } });
    expect(row.status, show(row)).toBe(201);
    const made = await call(request, admin, 'POST', '/api/reports', { data: { type: 'reports', attributes: { name, displayName: `CLI ${name}`, definition } } });
    expect(made.status, show(made)).toBe(201);
    id = resourceOf(made).id;
  });

  test.afterAll(async ({ request }) => {
    if (id !== '') await call(request, admin, 'DELETE', `/api/reports/${id}`);
    await dropScratch(request, admin, scratch);
  });

  test('the four commands', async () => {
    test.setTimeout(240_000);
    const listed = await cli('list', '--mine');
    expect(listed.status, listed.stderr).toBe(0);
    expect(listed.stdout).toContain(name);

    const shown = await cli('run', name, '--param', 'status=ACTIVE');
    expect(shown.status, shown.stderr).toBe(0);
    expect(shown.stdout).toContain('People');
    const figures = await cli('run', id, '--param', 'status=ACTIVE', '--output', 'json');
    expect(figures.status, figures.stderr).toBe(0);
    const result = JSON.parse(figures.stdout) as { datasets: { key: string; status: string }[] };
    expect(result.datasets.map(({ key, status }) => [key, status])).toEqual([['people', 'ok']]);

    const out = path.join(path.dirname(dir), 'people.csv');
    const exported = await cli('export', name, '--format', 'csv', '--param', 'status=ACTIVE', '--out', out);
    expect(exported.status, exported.stderr).toBe(0);
    expect(readFileSync(out, 'utf-8')).toContain('People');

    const good = path.join(path.dirname(dir), 'good.json');
    writeFileSync(good, JSON.stringify(definition));
    expect((await cli('check', good)).status).toBe(0);
    const bad = path.join(path.dirname(dir), 'bad.json');
    writeFileSync(bad, JSON.stringify({ ...definition, datasets: [{ ...definition.datasets[0], values: [{ key: 'n', fn: 'sum', field: 'email' }] }] }));
    const checked = await cli('check', bad);
    expect(checked.status).toBe(1);
    expect(checked.stdout).toMatch(/^error\t\/datasets\/0\/values\/0/m);
  });

  test('what is wrong has an exit code of its own', async () => {
    const missing = await cli('run', 'no-such-report', '--output', 'json');
    expect(missing.status).not.toBe(0);
    expect(firstError(missing).code, missing.stderr).toBeDefined();
    const noFormat = await cli('export', name, '--out', path.join(path.dirname(dir), 'x.bin'));
    expect(noFormat.status).toBe(2);
    for (const { stdout, stderr } of [missing, noFormat]) expect(`${stdout}${stderr}`).not.toContain(admin.token ?? 'no token');
  });
});
