// Spec p5/20 §6: `kelta config <type> list|get|schema|apply|delete`, driven through the binary the
// stack serves (support/cli.ts). The runs' stdin is not a terminal, so every write passes --yes
// unless a case checks the refusal. Kelta Next only; every case skips until the stack has built
// p5/20 (support/slices.ts).
import { writeFileSync } from 'node:fs';
import path from 'node:path';

import { expect, test } from '@playwright/test';

import { packagePrefix, packagePrefixes } from '../../support/package-prefix';
import { admin, call } from '../support/api';
import { configDir, firstError, login, run, type Run } from '../support/cli';
import { forSlice } from '../support/slices';

let counter = 0;
function unique(prefix: string): string {
  counter += 1;
  return `${prefix}_${Date.now().toString(36)}${counter}`.toLowerCase();
}

interface Outcome {
  outcome: 'applied' | 'unchanged' | 'planned';
  plan: { digest: string; steps: Array<{ action: string; type: string; key: string; destructive: boolean; cascade: unknown[]; changes: Array<{ pointer: string }> }> };
  apply: Record<string, unknown> | null;
}

function json<T>(result: Run): T {
  expect(result.status, result.stderr).toBe(0);
  return JSON.parse(result.stdout) as T;
}

test.describe('P5.20 kelta config commands', forSlice('p5/20'), () => {
  let dir = '';

  test.beforeAll(async ({ browser }) => {
    dir = configDir();
    await login(browser, dir);
  });

  async function kelta(args: string[], stdin?: string): Promise<Run> {
    return run(args, { dir, stdin });
  }

  function file(name: string, content: unknown): string {
    const target = path.join(dir, `${name}.json`);
    writeFileSync(target, `${JSON.stringify(content, null, 2)}\n`);
    return target;
  }

  function picklist(name: string, extra: Record<string, unknown> = {}): Record<string, unknown> {
    return { name, values: [{ value: 'low' }, { value: 'high' }], ...extra };
  }

  async function removePicklist(name: string): Promise<void> {
    const present = await kelta(['config', 'global-picklists', 'get', name]);
    if (present.status === 0) {
      const removed = await kelta(['config', 'global-picklists', 'delete', name, '--yes']);
      expect(removed.status, removed.stderr).toBe(0);
    }
  }

  test("config lists the tenant's types and their read-only flag", async () => {
    const types = json<Array<{ name: string; readOnly: boolean; package: string }>>(await kelta(['config', '--output', 'json']));
    const byName = new Map(types.map((type) => [type.name, type]));
    expect(byName.get('collections')?.readOnly).toBe(false);
    expect(byName.get('global-picklists')?.readOnly).toBe(false);
    expect(byName.get('permissions')?.readOnly).toBe(true);
  });

  test('an unknown type exits 2 and a read-only type refuses apply and delete', async () => {
    const unknown = await kelta(['config', 'no-such-type', 'list']);
    expect(unknown.status).toBe(2);
    expect(firstError(unknown).code).toBe('UNKNOWN_CONFIG_TYPE');

    const apply = await kelta(['config', 'permissions', 'apply', '-f', file('perm', { name: 'ACC_CLI' }), '--yes']);
    expect(apply.status).toBe(2);
    expect(firstError(apply).code).toBe('CONFIG_TYPE_READ_ONLY');
    const remove = await kelta(['config', 'permissions', 'delete', 'API_ACCESS', '--yes']);
    expect(remove.status).toBe(2);
    expect(firstError(remove).code).toBe('CONFIG_TYPE_READ_ONLY');
  });

  test('list and get print item forms, and a missing key exits 4', async () => {
    const name = unique('acc_cli');
    try {
      expect((await kelta(['config', 'global-picklists', 'apply', '-f', file(name, picklist(name)), '--yes'])).status).toBe(0);
      const rows = json<Array<{ key: string; provenance: string; content: Record<string, unknown> }>>(
        await kelta(['config', 'global-picklists', 'list', '--prefix', name, '--output', 'json']),
      );
      expect(rows.map((row) => row.key)).toEqual([name]);
      expect(rows[0]?.content).toMatchObject({ name });
      const got = json<Record<string, unknown>>(await kelta(['config', 'global-picklists', 'get', name]));
      expect(got).toMatchObject({ name, values: [{ value: 'low' }, { value: 'high' }] });
      const missing = await kelta(['config', 'global-picklists', 'get', unique('acc_absent')]);
      expect(missing.status).toBe(4);
      expect(firstError(missing).code).toBe('CONFIG_ITEM_NOT_FOUND');
    } finally {
      await removePicklist(name);
    }
  });

  test("schema prints the type's schema", async () => {
    const schema = json<Record<string, unknown>>(await kelta(['config', 'global-picklists', 'schema']));
    expect(schema['x-kn-type']).toBe('global-picklists');
    expect(schema['x-kn-natural-key']).toEqual(['name']);
  });

  test('apply -f creates, and the same apply again is unchanged', async () => {
    const name = unique('acc_cli');
    try {
      const source = file(name, picklist(name));
      const first = json<Outcome>(await kelta(['config', 'global-picklists', 'apply', '-f', source, '--yes', '--output', 'json']));
      expect(first.outcome).toBe('applied');
      expect(first.plan.steps).toMatchObject([{ action: 'create', type: 'global-picklists', key: name }]);
      const second = json<Outcome>(await kelta(['config', 'global-picklists', 'apply', '-f', source, '--yes', '--output', 'json']));
      expect(second.outcome).toBe('unchanged');
      expect(second.apply).toBeNull();
    } finally {
      await removePicklist(name);
    }
  });

  test('get then apply of the same item is unchanged', async () => {
    const name = unique('acc_cli');
    try {
      expect((await kelta(['config', 'global-picklists', 'apply', '-f', file(name, picklist(name, { description: 'kept' })), '--yes'])).status).toBe(0);
      const got = await kelta(['config', 'global-picklists', 'get', name]);
      expect(got.status, got.stderr).toBe(0);
      const again = json<Outcome>(await kelta(['config', 'global-picklists', 'apply', '-f', '-', '--yes', '--output', 'json'], got.stdout));
      expect(again.outcome).toBe('unchanged');
    } finally {
      await removePicklist(name);
    }
  });

  test('generated flags edit the live item and change only those pointers', async () => {
    const name = unique('acc_cli');
    try {
      expect((await kelta(['config', 'global-picklists', 'apply', '-f', file(name, picklist(name, { description: 'before' })), '--yes'])).status).toBe(0);
      const edited = json<Outcome>(
        await kelta(['config', 'global-picklists', 'apply', name, '--restricted', 'false', '--yes', '--show-values', '--output', 'json']),
      );
      expect(edited.outcome).toBe('applied');
      expect(edited.plan.steps).toHaveLength(1);
      expect(edited.plan.steps[0]?.changes.map((change) => change.pointer)).toEqual(['/restricted']);
      const after = json<Record<string, unknown>>(await kelta(['config', 'global-picklists', 'get', name]));
      expect(after).toMatchObject({ name, description: 'before', restricted: false });
    } finally {
      await removePicklist(name);
    }
  });

  test('a flag value of the wrong type is refused before any request', async () => {
    const name = unique('acc_cli');
    const refused = await kelta(['config', 'global-picklists', 'apply', name, '--restricted', 'maybe', '--yes']);
    expect(refused.status).toBe(2);
    expect(firstError(refused).code).toBe('INVALID_ARGUMENTS');
    const absent = await kelta(['config', 'global-picklists', 'get', name]);
    expect(absent.status).toBe(4);
  });

  test('a flag that changes the natural key is KEY_MISMATCH', async () => {
    const name = unique('acc_cli');
    const other = unique('acc_cli');
    try {
      expect((await kelta(['config', 'global-picklists', 'apply', '-f', file(name, picklist(name)), '--yes'])).status).toBe(0);
      const refused = await kelta(['config', 'global-picklists', 'apply', name, '--name', other, '--yes']);
      expect(refused.status).toBe(2);
      expect(firstError(refused).code).toBe('KEY_MISMATCH');
      expect((await kelta(['config', 'global-picklists', 'get', other])).status).toBe(4);
    } finally {
      await removePicklist(name);
    }
  });

  test('without a terminal and without --yes a write is refused, and --dry-run plans', async () => {
    const name = unique('acc_cli');
    const source = file(name, picklist(name));
    const refused = await kelta(['config', 'global-picklists', 'apply', '-f', source]);
    expect(refused.status).toBe(2);
    expect(firstError(refused).code).toBe('CONFIRMATION_REQUIRED');
    const planned = json<Outcome>(await kelta(['config', 'global-picklists', 'apply', '-f', source, '--dry-run', '--output', 'json']));
    expect(planned.outcome).toBe('planned');
    expect(planned.plan.steps).toMatchObject([{ action: 'create', key: name }]);
    expect((await kelta(['config', 'global-picklists', 'get', name])).status).toBe(4);
  });

  test('a destructive plan without --allow-destructive is not applied', async () => {
    // A step on a guard setting is destructive (spec p2/31 R18, R49); this one is also the tenant
    // setting at an x-kn-env position, which the items form takes as this tenant's value (C2).
    const setting = { key: 'edge.cors.allowed-origin-patterns', scope: 'tenant', value: ['https://acc-cli.example.com'] };
    const source = file('guard-setting', setting);
    let key: string | null = null;
    try {
      const refused = await kelta(['config', 'setting-values', 'apply', '-f', source, '--yes']);
      expect(refused.status).toBe(5);
      expect(firstError(refused).code).toBe('DESTRUCTIVE_NOT_ALLOWED');
      const applied = json<Outcome>(await kelta(['config', 'setting-values', 'apply', '-f', source, '--yes', '--allow-destructive', '--output', 'json']));
      expect(applied.outcome).toBe('applied');
      const step = applied.plan.steps.find((candidate) => candidate.type === 'setting-values');
      expect(step?.destructive).toBe(true);
      key = step?.key ?? null;
    } finally {
      if (key !== null) await kelta(['config', 'setting-values', 'delete', key, '--yes']);
    }
  });

  test('delete shows the cascade and removes the item', async ({ request }) => {
    const collection = unique('acc_cli_c');
    const idPrefix = packagePrefix(await packagePrefixes(request, admin, call, [collection]), collection);
    try {
      expect(
        (await kelta(['config', 'collections', 'apply', '-f', file(collection, { name: collection, displayName: collection, idPrefix }), '--yes'])).status,
      ).toBe(0);
      expect(
        (await kelta(['config', 'fields', 'apply', '-f', file(`${collection}-f`, { collectionId: collection, name: 'title', fieldType: 'STRING', displayName: 'title' }), '--yes']))
          .status,
      ).toBe(0);
      const refused = await kelta(['config', 'collections', 'delete', collection]);
      expect(refused.status).toBe(2);
      expect(firstError(refused).code).toBe('CONFIRMATION_REQUIRED');
      const removed = json<Outcome>(await kelta(['config', 'collections', 'delete', collection, '--yes', '--output', 'json']));
      expect(removed.outcome).toBe('applied');
      const step = removed.plan.steps.find((candidate) => candidate.key === collection);
      expect(step).toMatchObject({ action: 'delete', destructive: true });
      expect(JSON.stringify(step?.cascade ?? [])).toContain(`${collection}.title`);
      expect((await kelta(['config', 'collections', 'get', collection])).status).toBe(4);
    } finally {
      const left = await kelta(['config', 'collections', 'get', collection]);
      if (left.status === 0) await kelta(['config', 'collections', 'delete', collection, '--yes']);
    }
  });

  test('delete of a missing key exits 4 and plans nothing', async () => {
    const missing = await kelta(['config', 'global-picklists', 'delete', unique('acc_absent'), '--yes']);
    expect(missing.status).toBe(4);
    expect(firstError(missing).code).toBe('CONFIG_ITEM_NOT_FOUND');
  });

  test('--output json prints the outcome, the plan and the apply', async () => {
    const name = unique('acc_cli');
    try {
      const result = json<Outcome>(await kelta(['config', 'global-picklists', 'apply', '-f', file(name, picklist(name)), '--yes', '--output', 'json']));
      expect(Object.keys(result).sort()).toEqual(['apply', 'outcome', 'plan']);
      expect(result.plan.digest).toMatch(/^[0-9a-f]{64}$/);
      expect(result.apply).toMatchObject({ outcome: 'applied', planDigest: result.plan.digest });
    } finally {
      await removePicklist(name);
    }
  });

  test('an admin round trip: collection, field, validation rule, a refused record, delete', async ({ request }) => {
    const collection = unique('acc_cli_r');
    const idPrefix = packagePrefix(await packagePrefixes(request, admin, call, [collection]), collection);
    try {
      expect(
        (await kelta(['config', 'collections', 'apply', '-f', file(collection, { name: collection, displayName: collection, idPrefix }), '--yes'])).status,
      ).toBe(0);
      expect(
        (await kelta(['config', 'fields', 'apply', '-f', file(`${collection}-f`, { collectionId: collection, name: 'title', fieldType: 'STRING', displayName: 'title' }), '--yes']))
          .status,
      ).toBe(0);
      const rule = { collectionId: collection, name: 'no-bad', errorConditionFormula: "title = 'bad'", errorMessage: 'No' };
      expect((await kelta(['config', 'validation-rules', 'apply', '-f', file(`${collection}-r`, rule), '--yes'])).status).toBe(0);
      const record = await kelta(
        ['api', 'POST', `/api/${collection}`, '--data', '-', '--yes'],
        JSON.stringify({ data: { type: collection, attributes: { title: 'bad' } } }),
      );
      expect(record.status, record.stdout).toBe(1);
      expect(record.stderr + record.stdout).toContain('No');
      const removed = await kelta(['config', 'collections', 'delete', collection, '--yes']);
      expect(removed.status, removed.stderr).toBe(0);
    } finally {
      const left = await kelta(['config', 'collections', 'get', collection]);
      if (left.status === 0) await kelta(['config', 'collections', 'delete', collection, '--yes']);
    }
  });
});
