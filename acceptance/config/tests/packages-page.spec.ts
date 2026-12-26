/**
 * The packages page (kn-dev spec p2/36 R23, R24, C6): `/setup/packages` in the setup bundle, driven
 * in a browser signed in through the issuer. Bundles are packed by the candidate `kn`
 * (`KN_CONFIG_BIN`) from real sealed exports, so the page reads what a user would upload.
 */
import { withCollectionPrefix } from '../../support/wire';
import { mkdir, mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { gunzipSync } from 'node:zlib';
import { expect, test, type APIRequestContext, type Page } from '@playwright/test';
import { call, uniqueName } from '../support/api';
import { openPackages } from '../support/browser';
import { bundleOf, collectionPrefix, install, manifest, rows, sealedTree, seed, type SeedRecord } from '../support/bundle';
import { kn } from '../support/cli';
import { describeCollection, fieldKey } from '../support/fixtures';
import { forSlice } from '../support/slices';
import type { TreeFile } from '../support/tree';

/** The file names of an uncompressed ustar (regular entries, a pax `path` record naming the next
 * one; the page's own reader checks the rest). */
function tarNames(tar: Buffer): string[] {
  const names: string[] = [];
  let pax: string | null = null;
  for (let at = 0; at + 512 <= tar.length; ) {
    const block = tar.subarray(at, at + 512);
    if (block.every((byte) => byte === 0)) break;
    const field = (from: number, width: number) => block.subarray(from, from + width).toString('utf8').replace(/\0.*$/s, '');
    const size = Number.parseInt(field(124, 12).trim(), 8);
    if (field(156, 1) === 'x') {
      pax = /^\d+ path=(.*)\n$/s.exec(tar.subarray(at + 512, at + 512 + size).toString('utf8'))?.[1] ?? null;
    } else {
      const prefix = field(345, 155);
      names.push(pax ?? (prefix === '' ? field(0, 100) : `${prefix}/${field(0, 100)}`));
      pax = null;
    }
    at += 512 + Math.ceil(size / 512) * 512;
  }
  return names;
}

test.describe('the packages page', forSlice('p2/36'), () => {
  let root = '';
  test.beforeEach(async () => {
    root = await mkdtemp(join(tmpdir(), 'kn-p236-page-'));
  });
  test.afterEach(async () => {
    await rm(root, { recursive: true, force: true });
  });

  /** Packs `files` and `seeds` into a bundle file with the candidate `kn`. */
  async function pack(files: readonly TreeFile[], name: string, version: string, seeds: readonly SeedRecord[] = []): Promise<string> {
    const tree = join(root, `${name}-${version}`);
    for (const file of files) {
      await mkdir(dirname(join(tree, file.path)), { recursive: true });
      await writeFile(join(tree, file.path), file.content);
    }
    for (const { collection, ...record } of seeds) {
      const path = join(tree, 'seed', collection, `k~${record.key}.json`);
      await mkdir(dirname(path), { recursive: true });
      await writeFile(path, JSON.stringify(record));
    }
    const out = join(root, `${name}-${version}.kn-bundle.tgz`);
    const run = await kn(['config', 'bundle', 'pack', '--dir', tree, '--name', name, '--version', version, '--out', out], null);
    expect(run.code, run.stderr).toBe(0);
    return out;
  }

  /**
   * Plans `file` on the page. The shell renders the page again when the tenant's authorization
   * changes (this case's own collection converging on a replica), which drops a plan in flight
   * (Phase 2 gate run 42766374935, all-in-one attempt 2): one more upload, then the plan must show.
   */
  async function upload(page: Page, file: string): Promise<void> {
    const plan = page.getByTestId('packages-plan');
    for (const last of [false, true]) {
      await page.getByTestId('packages-file').setInputFiles(file);
      await page.getByTestId('packages-plan-button').click();
      if (last) await expect(plan).toBeVisible();
      else if (await plan.waitFor({ timeout: 15_000 }).then(() => true, () => false)) return;
    }
  }

  /**
   * Installs version 1 (fields `title`, `dropped`, `edited`), edits `edited` outside the bundle, and
   * packs version 2 without `dropped`: its plan deletes `dropped` and keeps the edit.
   */
  async function upgrade(request: APIRequestContext): Promise<{ name: string; file: string }> {
    const name = uniqueName();
    const bundleName = name.replaceAll('_', '-');
    const first = await sealedTree(request, name, ['title', 'dropped', 'edited']);
    const second = await sealedTree(request, name, ['title', 'edited'], undefined, collectionPrefix(first, name));
    expect((await install(request, first, bundleOf(manifest(bundleName, '1.0.0')))).status).toBe(201);
    await describeCollection(request, { name, id: await collectionId(request, name) }, 'edited by the tenant');
    return { name, file: await pack(second, bundleName, '2.0.0') };
  }

  async function collectionId(request: APIRequestContext, name: string): Promise<string> {
    const found = await call(request, 'GET', `/api/collections?filter[name]=${name}`);
    const data = found.body.data;
    if (!Array.isArray(data) || data.length !== 1) throw new Error(`no collection ${name}`);
    return String((data[0] as { id?: unknown }).id);
  }

  test('an upload shows the plan with destructive steps and conflicts apart', async ({ page, request }) => {
    const { name, file } = await upgrade(request);
    await openPackages(page);
    await upload(page, file);
    await expect(page.getByTestId('packages-destructive')).toContainText(fieldKey(name, 'dropped'));
    await expect(page.getByTestId('packages-conflicts')).toContainText(name);
    await expect(page.getByTestId('packages-destructive')).not.toContainText(fieldKey(name, 'title'));
  });

  test('a destructive plan needs an explicit tick', async ({ page, request }) => {
    const { name, file } = await upgrade(request);
    await openPackages(page);
    await upload(page, file);
    await expect(page.getByTestId('packages-apply')).toBeDisabled();
    await page.getByTestId('packages-destructive-tick').click();
    await page.getByTestId('packages-apply').click();
    await expect(page.getByTestId('packages-result')).toBeVisible();
    const fields = await call(request, 'GET', `/api/fields?filter[name]=dropped&page[size]=200`);
    const left = (Array.isArray(fields.body.data) ? fields.body.data : []).filter((f) =>
      JSON.stringify(f).includes(name),
    );
    expect(left).toHaveLength(0);
  });

  test('apply is impossible while the plan is stale or blocked', async ({ page, request }) => {
    const name = uniqueName();
    const file = await pack(await sealedTree(request, name), name.replaceAll('_', '-'), '1.0.0', [
      seed(name, 'one', { title: 'One' }),
    ]);
    await openPackages(page);
    await upload(page, file);
    await expect(page.getByTestId('packages-apply')).toBeEnabled();
    // A changed seed choice is a different request: the plan no longer describes it.
    await page.getByTestId('packages-seed').click();
    await expect(page.getByTestId('packages-apply')).toBeDisabled();
    await expect(page.getByTestId('packages-apply-block')).toBeVisible();
    await page.getByTestId('packages-seed').click();
    await page.getByTestId('packages-plan-button').click();
    await expect(page.getByTestId('packages-apply')).toBeEnabled();
    // The target moves between plan and apply: the server answers PLAN_STALE and the page stops.
    const other = uniqueName();
    const made = await withCollectionPrefix(other, (idPrefix) => call(request, 'POST', '/api/collections', {
      data: { type: 'collections', attributes: { name: other, displayName: other, idPrefix } },
    }));
    expect(made.status).toBe(201);
    await page.getByTestId('packages-apply').click();
    await expect(page.getByTestId('packages-result-error')).toBeVisible();
    await expect(page.getByTestId('packages-apply')).toBeDisabled();
  });

  test('the seed checkbox skips the seeds', async ({ page, request }) => {
    const name = uniqueName();
    const file = await pack(await sealedTree(request, name), name.replaceAll('_', '-'), '1.0.0', [
      seed(name, 'one', { title: 'One' }),
    ]);
    await openPackages(page);
    await page.getByTestId('packages-seed').click();
    await upload(page, file);
    await page.getByTestId('packages-apply').click();
    await expect(page.getByTestId('packages-result')).toBeVisible();
    expect(await rows(request, name)).toHaveLength(0);
  });

  test('a failed apply shows its error and history shows the row', async ({ page, request }) => {
    const name = uniqueName();
    // The seed names a field the collection lacks: the config applies, the seed records fail.
    const file = await pack(await sealedTree(request, name), name.replaceAll('_', '-'), '1.0.0', [
      seed(name, 'one', { not_a_field: 'x' }),
    ]);
    await openPackages(page);
    await upload(page, file);
    await page.getByTestId('packages-apply').click();
    await expect(page.getByTestId('packages-result-error')).toBeVisible();
    await expect(page.getByTestId('packages-history')).toContainText('partial');
    await expect(page.getByTestId('packages-history')).toContainText(name.replaceAll('_', '-'));
  });

  test('export packs a bundle in the browser with no seeds', async ({ page }) => {
    await openPackages(page);
    await page.getByTestId('packages-export-name').fill('tenant-export');
    const download = page.waitForEvent('download');
    await page.getByTestId('packages-export').click();
    const saved = join(root, 'export.kn-bundle.tgz');
    await (await download).saveAs(saved);
    const names = tarNames(gunzipSync(await readFile(saved)));
    expect(names).toContain('bundle.json');
    expect(names).toContain('tree/config-tree.json');
    expect(names.filter((entry) => entry.startsWith('seed/'))).toEqual([]);
  });
});
