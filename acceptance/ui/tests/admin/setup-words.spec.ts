/**
 * P8.43 — the words Setup shows (spec specs/p8/43-setup-repair.md R9, R11, R14): every field has a
 * label in words and no served help text cites a spec. Reads only. Passed on a local
 * stack, 2027-01-01.
 */
import type { APIRequestContext } from '@playwright/test';
import { forSlice } from '../../support/slices';
import { api, expect, isRecord, requireSlices, test } from '../../support/ui';

/** A spec id, a rule number in brackets, or the word "spec" before an id. */
const CITATION = /\bkn-dev specs?\b|\bspecs? (?:p\d|ops\/)|\bp\d{1,2}\/\d{2}\b|\((?:[RCDXS]\d{1,3}[a-z]?)(?:[,;) –-]|$)/i;

type Row = Record<string, unknown>;
const attributesOf = (row: Row): Row => (isRecord(row.attributes) ? row.attributes : {});

/** Every row of a list, page by page. */
async function all(request: APIRequestContext, path: string): Promise<readonly Row[]> {
  const rows: Row[] = [];
  for (let number = 1; ; number += 1) {
    const join = path.includes('?') ? '&' : '?';
    const page = await api(request, 'GET', `${path}${join}page[size]=200&page[number]=${number}`);
    expect(page.status, `${path}: ${page.text.slice(0, 300)}`).toBe(200);
    const found = Array.isArray(page.body.data) ? page.body.data.filter(isRecord) : [];
    rows.push(...found);
    if (found.length < 200) return rows;
  }
}

async function typeNames(request: APIRequestContext): Promise<readonly string[]> {
  const types = await api(request, 'GET', '/api/admin/config/types');
  expect(types.status).toBe(200);
  const rows = Array.isArray(types.body.data) ? types.body.data.filter(isRecord) : [];
  expect(rows.length).toBeGreaterThan(20);
  return rows.map((row) => String(attributesOf(row).name));
}

async function definition(request: APIRequestContext, name: string): Promise<Row> {
  const reply = await api(request, 'GET', `/api/collection-definitions/${name}`);
  expect(reply.status, `${name}: ${reply.text.slice(0, 300)}`).toBe(200);
  return isRecord(reply.body.data) ? attributesOf(reply.body.data) : {};
}

test.describe('P8.43 words in Setup', forSlice('p8/43'), () => {
  requireSlices();

  test("every config type's fields are named in words, once each", async ({ request }) => {
    test.setTimeout(180_000);
    const wrong: string[] = [];
    for (const name of await typeNames(request)) {
      const fields = (await definition(request, name)).fields;
      const labels = new Map<string, string>();
      for (const field of Array.isArray(fields) ? fields.filter(isRecord) : []) {
        const label = typeof field.displayName === 'string' ? field.displayName : '';
        const at = `${name}.${String(field.name)}: "${label}"`;
        // Words start with a capital or a digit, and never run together in camelCase. DPoP is its
        // standard's own spelling.
        if (!/^[A-Z0-9]/.test(label) || /[a-z][A-Z]/.test(label.replace(/\bURIs\b|\bIDs\b|\bDPoP\b/g, ''))) wrong.push(at);
        const other = labels.get(label);
        if (other !== undefined) wrong.push(`${at} is also ${other}`);
        labels.set(label, String(field.name));
      }
    }
    expect(wrong).toEqual([]);
    const audit = (await definition(request, 'lifecycles')).fields;
    expect(Array.isArray(audit) ? audit.find((field) => isRecord(field) && field.name === 'createdAt') : undefined).toMatchObject({
      displayName: 'Created at',
    });
  });

  test('no served text cites a spec', async ({ request }) => {
    test.setTimeout(180_000);
    const wrong: string[] = [];
    const check = (at: string, text: unknown) => {
      if (typeof text === 'string' && CITATION.test(text)) wrong.push(`${at}: ${text.slice(0, 120)}`);
    };
    for (const name of await typeNames(request)) {
      const attributes = await definition(request, name);
      check(name, attributes.description);
      for (const field of Array.isArray(attributes.fields) ? attributes.fields.filter(isRecord) : []) {
        check(`${name}.${String(field.name)}`, field.description);
      }
    }
    // The catalogs whose descriptions Setup, the designers and the matrices show.
    for (const catalog of [
      'permissions',
      'event-types',
      'job-types',
      'flow-tools',
      'credential-types',
      'field-types',
      'components',
      'ui-views',
      'ui-routes',
    ]) {
      const rows = await all(request, `/api/${catalog}`);
      expect(rows.length, catalog).toBeGreaterThan(0);
      for (const row of rows) check(`${catalog}/${String(row.id)}`, attributesOf(row).description);
    }
    const settings = await api(request, 'GET', '/api/admin/settings');
    expect(settings.status, settings.text.slice(0, 300)).toBe(200);
    const shown = Array.isArray(settings.body.data) ? settings.body.data.filter(isRecord) : [];
    expect(shown.length).toBeGreaterThan(0);
    // A setting row holds its definition; every `description` in it is read by a person.
    const descriptions = (at: string, value: unknown): void => {
      if (Array.isArray(value)) for (const item of value) descriptions(at, item);
      if (!isRecord(value)) return;
      check(at, value.description);
      for (const member of Object.values(value)) descriptions(at, member);
    };
    for (const row of shown) descriptions(`setting ${String(row.id)}`, row.attributes);
    expect(wrong).toEqual([]);
  });
});
