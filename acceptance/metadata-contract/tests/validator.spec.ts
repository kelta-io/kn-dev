// The write validator agrees with each schema (kn-dev spec p2/08 → Schema generation, Validator
// agreement). For every writable config type, each constraint of each plain property is broken
// alone and the record API must refuse it at that property's pointer. Kelta Next only.
import { expect, test, type APIRequestContext } from '@playwright/test';
import { call, expectErrorAt, resourceOf, show, type ApiResult } from '../support/api';
import { builders, type Prepared } from '../support/builders';
import { configTypes, items, typeSchema, writableProperties, type JsonObject } from '../support/config';
import { forSlice } from '../support/slices';

interface Violation {
  readonly property: string;
  readonly what: string;
  apply(body: Record<string, unknown>): void;
}

const WRONG_TYPE: Record<string, unknown> = { string: { not: 'a string' }, integer: 'x1', number: 'x1', boolean: 'maybe', array: 'x' };
/** A value of the property's own type, so only the read-only rule can refuse it. */
const READ_ONLY_VALUE: Record<string, unknown> = { string: 'p208', integer: 7, number: 7, boolean: true, array: [], object: {} };
const PATTERN_PROBES = ['', ' ', '!', 'A B', '-', '0', 'ÿ', 'a'.repeat(300)];

/** One violation per constraint of each plain property (no reference, $ref or schema-from). */
function violations(schema: JsonObject): Violation[] {
  const out: Violation[] = [];
  const required = new Set(Array.isArray(schema.required) ? (schema.required as string[]) : []);
  for (const [name, p] of writableProperties(schema)) {
    if (required.has(name)) out.push({ property: name, what: 'missing required', apply: (b) => void delete b[name] });
    if (p['x-kn-ref'] !== undefined || p.$ref !== undefined || p['x-kn-schema-from'] !== undefined) continue;
    const type = typeof p.type === 'string' ? p.type : null;
    if (type === null) continue;
    out.push({ property: name, what: `type ${type}`, apply: (b) => void (b[name] = WRONG_TYPE[type]) });
    if (typeof p.maxLength === 'number' && p.maxLength < 100_000) {
      const n = p.maxLength + 1;
      out.push({ property: name, what: `maxLength ${p.maxLength}`, apply: (b) => void (b[name] = 'a'.repeat(n)) });
    }
    if (typeof p.minLength === 'number' && p.minLength > 1) {
      const n = p.minLength - 1;
      out.push({ property: name, what: `minLength ${p.minLength}`, apply: (b) => void (b[name] = 'a'.repeat(n)) });
    }
    if (typeof p.pattern === 'string') {
      const re = new RegExp(p.pattern, 'u');
      const probe = PATTERN_PROBES.find((s) => !re.test(s));
      if (probe !== undefined) out.push({ property: name, what: `pattern ${p.pattern}`, apply: (b) => void (b[name] = probe) });
    }
    if (Array.isArray(p.enum) && p.enum.every((v) => typeof v === 'string')) {
      out.push({ property: name, what: 'enum', apply: (b) => void (b[name] = 'not-in-the-enum-p208') });
    }
    if (typeof p.minimum === 'number' && Number.isSafeInteger(p.minimum - 1)) {
      const v = p.minimum - 1;
      out.push({ property: name, what: `minimum ${p.minimum}`, apply: (b) => void (b[name] = v) });
    }
    if (typeof p.maximum === 'number' && Number.isSafeInteger(p.maximum + 1)) {
      const v = p.maximum + 1;
      out.push({ property: name, what: `maximum ${p.maximum}`, apply: (b) => void (b[name] = v) });
    }
  }
  return out;
}

async function post(request: APIRequestContext, type: string, attributes: Record<string, unknown>): Promise<ApiResult> {
  return call(request, 'POST', `/api/${type}`, { data: { type, attributes } });
}

/** Deletes what a create made (a refused create made nothing). */
async function undo(request: APIRequestContext, type: string, result: ApiResult): Promise<void> {
  if (result.status !== 201) return;
  await call(request, 'DELETE', `/api/${type}/${resourceOf(result).id}?confirmDestructive=true`);
}

test.describe('the validator agrees with the schema', forSlice('p2/08'), () => {
  test('each schema constraint is refused at its pointer', async ({ request }) => {
    for (const t of (await configTypes(request)).filter((c) => !c.readOnly)) {
      const builder = builders[t.name];
      expect(builder, `builder for ${t.name}`).toBeDefined();
      const prepared: Prepared | null = await builder.prepare(request);
      if (prepared === null) continue;
      try {
        const { schema } = await typeSchema(request, t.name);
        for (const v of violations(schema)) {
          const body = prepared.body();
          v.apply(body);
          const result = await post(request, t.name, body);
          await undo(request, t.name, result);
          await test.step(`${t.name}.${v.property}: ${v.what}`, async () => {
            expectErrorAt(result, 400, `/data/attributes/${v.property}`);
          });
        }
      } finally {
        await prepared.cleanup();
      }
    }
  });

  test("the builder's body is accepted and becomes an item of the type", async ({ request }) => {
    for (const t of (await configTypes(request)).filter((c) => !c.readOnly)) {
      const prepared = await builders[t.name]?.prepare(request);
      if (prepared === undefined || prepared === null) continue;
      try {
        const before = (await items(request, t.name, { provenance: 'tenant' })).length;
        const result = await post(request, t.name, prepared.body());
        expect(result.status, `${t.name}: ${show(result)}`).toBe(201);
        expect((await items(request, t.name, { provenance: 'tenant' })).length, `${t.name}: one more tenant item`).toBe(before + 1);
        await undo(request, t.name, result);
      } finally {
        await prepared.cleanup();
      }
    }
  });

  test('a readOnly property is refused', async ({ request }) => {
    for (const t of (await configTypes(request)).filter((c) => !c.readOnly)) {
      const prepared = await builders[t.name]?.prepare(request);
      if (prepared === undefined || prepared === null) continue;
      try {
        const { schema } = await typeSchema(request, t.name);
        for (const [name, raw] of Object.entries(schema.properties as JsonObject)) {
          const p = raw as JsonObject;
          if (p.readOnly !== true) continue;
          const value = READ_ONLY_VALUE[typeof p.type === 'string' ? p.type : 'string'] ?? 'p208';
          const body = { ...prepared.body(), [name]: value };
          const result = await post(request, t.name, body);
          await undo(request, t.name, result);
          await test.step(`${t.name}.${name}`, async () => {
            expectErrorAt(result, 400, `/data/attributes/${name}`, 'systemMaintained');
          });
        }
      } finally {
        await prepared.cleanup();
      }
    }
  });

  test('an unknown attribute is ignored (p1/03 R17)', async ({ request }) => {
    for (const t of (await configTypes(request)).filter((c) => !c.readOnly)) {
      const prepared = await builders[t.name]?.prepare(request);
      if (prepared === undefined || prepared === null) continue;
      try {
        const result = await post(request, t.name, { ...prepared.body(), zzUnknownP208: 1 });
        expect(result.status, `${t.name}: ${show(result)}`).toBe(201);
        expect(resourceOf(result).attributes).not.toHaveProperty('zzUnknownP208');
        await undo(request, t.name, result);
      } finally {
        await prepared.cleanup();
      }
    }
  });
});
