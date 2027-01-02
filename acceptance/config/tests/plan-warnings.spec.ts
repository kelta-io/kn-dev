/**
 * P8.44e: a plan says what it costs before it is applied (spec specs/p8/44-data-safety.md, R34, R35).
 * Nothing is applied. Status: written with the spec, not yet run.
 */
import { mkdir, mkdtemp, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { expect, test } from '@playwright/test';

import { admin } from '../support/api';
import { kn } from '../support/cli';
import { createCollection, createRecord, dropCollection, fieldKey, type Built } from '../support/fixtures';
import { forSlice } from '../support/slices';
import { authored, exportTree, fileOf, plan, without, type TreeFile } from '../support/tree';

test.describe('P8.44e plan warnings', forSlice('p8/44e'), () => {
  let built: Built;
  test.beforeAll(async ({ request }) => {
    built = await createCollection(request, ['title', 'notes']);
    await createRecord(request, built, { title: 'one', notes: 'kept for the count' });
    await createRecord(request, built, { title: 'two', notes: 'also kept' });
    await createRecord(request, built, { title: 'three' });
  });
  test.afterAll(async ({ request }) => {
    await dropCollection(request, built);
  });

  test('the CLI prints how many values a drop removes', async ({ request }) => {
    const notes = fieldKey(built.name, 'notes');
    const files = without(authored(await exportTree(request)), 'fields', notes);
    const root = await mkdtemp(join(tmpdir(), 'kn-p844-'));
    try {
      for (const file of files) {
        await mkdir(dirname(join(root, file.path)), { recursive: true });
        await writeFile(join(root, file.path), file.content);
      }
      const shown = await kn(['config', 'plan', '--base-url', admin.base, '--dir', root, '--environment', 'default', '--mode', 'full'], admin.token);
      expect(shown.code, shown.stderr).toBe(0);
      const line = shown.stdout.split('\n').find((text) => text.includes(notes));
      expect(line, shown.stdout).toMatch(/destructive.*drops 2 values/);
    } finally {
      await rm(root, { recursive: true, force: true });
    }
  });

  test('a field that becomes required counts the records without a value', async ({ request }) => {
    const notes = fieldKey(built.name, 'notes');
    const files = authored(await exportTree(request));
    const field = fileOf(files, 'fields', notes);
    const content = `${JSON.stringify({ ...(JSON.parse(field.content) as Record<string, unknown>), required: true }, null, 2)}\n`;
    const changed: TreeFile[] = files.map((file) => (file.path === field.path ? { path: file.path, content } : file));
    const found = await plan(request, changed);
    expect(found.attributes.meta).toMatchObject({ requiredViolations: [{ type: 'fields', key: notes, count: 1, complete: true }] });
    // It informs and blocks nothing: the step is an ordinary update.
    expect(found.steps.find((step) => step.key === notes)).toMatchObject({ action: 'update' });
  });
});
