import { mkdtempSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';

import { describe, expect, it } from 'vitest';

import { BASE, ISSUER, ORIGIN } from '../testing/fakes.ts';
import { installReports, REPORT } from '../testing/reports.ts';
import { cli } from '../testing/seed.ts';
import { world } from '../testing/world.ts';

const USER = 'usr_0TSGDS8uxt4S960m2jATon';

describe('public API only (kn-dev spec p5/21 C1)', () => {
  it("every command's requests go to the tenant API or the recorded issuer", async () => {
    const { rt, fake } = await world();
    const record = fake.put('accounts', { name: 'A' });
    fake.flows.push({ id: 'f1', name: 'job' });
    fake.runs.set('run-1', { attributes: { status: 'WAITING' }, relationships: {} });
    const out = path.join(mkdtempSync(path.join(tmpdir(), 'kn-cli-routes-')), 'link');
    installReports(fake);
    const pdf = path.join(mkdtempSync(path.join(tmpdir(), 'kn-cli-routes-')), 'report.pdf');
    const definition = path.join(mkdtempSync(path.join(tmpdir(), 'kn-cli-routes-')), 'definition.json');
    writeFileSync(definition, '{}');
    const runs: string[][] = [
      ['records', 'list', 'accounts'],
      ['records', 'get', 'accounts', record.id],
      ['records', 'create', 'accounts', '--set', 'name=B'],
      ['records', 'update', 'accounts', record.id, '--set', 'name=C'],
      ['records', 'delete', 'accounts', record.id, '--yes'],
      ['records', 'search', 'Acme'],
      ['flow-runs', 'start', 'job'],
      ['flow-runs', 'list'],
      ['flow-runs', 'get', 'run-1', '--steps'],
      ['flow-runs', 'cancel', 'run-1', '--yes'],
      ['flow-runs', 'retry', 'run-1'],
      ['reports', 'list', '--mine'],
      ['reports', 'run', REPORT],
      ['reports', 'export', REPORT, '--format', 'pdf', '--out', pdf],
      ['reports', 'check', definition],
      ['users', 'invite', USER],
      ['users', 'reset-password', USER, '--yes'],
      ['users', 'claim-link', USER, '--out', out, '--yes'],
      ['users', 'sign-ins', USER],
      ['tokens', 'list'],
      ['tokens', 'create', '--name', 'x'],
      ['tokens', 'revoke', 'tok-1', '--yes'],
      ['quotas', 'list'],
      ['quotas', 'set', 'quota.records.max', '1', '--tenant', 'beta', '--yes'],
      ['quotas', 'clear', 'quota.records.max', '--tenant', 'beta', '--yes'],
      ['tenants', 'list'],
      ['tenants', 'get', 'beta'],
      ['tenants', 'create', '--slug', 'g', '--name', 'G', '--admin-email', 'a@g.example.com'],
      ['tenants', 'update', 'beta', '--name', 'B'],
      ['audit', 'events'],
      ['audit', 'config'],
      ['audit', 'platform'],
    ];
    for (const argv of runs) {
      rt.requests.length = 0;
      expect(await cli(rt, argv), argv.join(' ')).toBe(0);
      expect(rt.requests.length, argv.join(' ')).toBeGreaterThan(0);
      for (const request of rt.requests) {
        const ok = request.url.startsWith(`${BASE}/api/`) || request.url.startsWith(`${ISSUER}/`);
        expect(ok, `${argv.join(' ')}: ${request.url}`).toBe(true);
        expect(request.url.includes('/internal/'), request.url).toBe(false);
        expect(Object.keys(request.headers)).not.toContain('kn-assertion');
        expect(request.redirect).toBe('manual');
      }
      if (argv[0] !== 'users' || argv[1] === 'sign-ins') {
        expect(rt.requests.every((r) => r.url.startsWith(`${ORIGIN}/acme/api/`))).toBe(true);
      }
    }
  });
});
