// The write validator agrees with each schema (kn-dev spec p2/08 → Schema generation, Validator
// agreement). For every writable config type, each constraint of each plain property is broken
// alone and the record API must refuse it at that property's pointer. Kelta Next only.
import { expect, test, type APIRequestContext } from '@playwright/test';
import { call, expectErrorAt, resourceOf, show, type ApiResult } from '../support/api';
import { builders, deactivateCurrency, type Prepared } from '../support/builders';
import { configTypes, itemCount, typeSchema, writableProperties, type JsonObject } from '../support/config';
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
function violations(configType: string, schema: JsonObject): Violation[] {
  const out: Violation[] = [];
  const required = new Set(Array.isArray(schema.required) ? (schema.required as string[]) : []);
  for (const [name, p] of writableProperties(schema)) {
    // p10/12 R4 allocates a prompt version on create; the item schema still requires it.
    if (required.has(name) && !(configType === 'llm-prompts' && name === 'version')) {
      out.push({ property: name, what: 'missing required', apply: (b) => void delete b[name] });
    }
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

const schemas = new Map<string, JsonObject>();

/** The type's schema, read once per run. */
async function schemaOf(request: APIRequestContext, type: string): Promise<JsonObject> {
  const known = schemas.get(type);
  if (known !== undefined) return known;
  const { schema } = await typeSchema(request, type);
  schemas.set(type, schema);
  return schema;
}

/** The by-id reference of `name` (`x-kn-ref` with `by: "id"`), or null: it is a relationship. */
function byIdRef(schema: JsonObject, name: string): JsonObject | null {
  const p = (schema.properties as JsonObject)[name] as JsonObject | undefined;
  const ref = p?.['x-kn-ref'] as JsonObject | undefined;
  return ref !== undefined && ref.by === 'id' ? ref : null;
}

/** The pointer the record API answers for `name`: a by-id reference is a relationship (spec p2/40 D6). */
function pointerOf(schema: JsonObject, name: string): string {
  return byIdRef(schema, name) === null ? `/data/attributes/${name}` : `/data/relationships/${name}`;
}

/** POST /api/<type> with a flat body: by-id references go as relationships. */
async function post(request: APIRequestContext, type: string, body: Record<string, unknown>): Promise<ApiResult> {
  const schema = await schemaOf(request, type);
  const attributes: Record<string, unknown> = {};
  const relationships: Record<string, unknown> = {};
  for (const [name, value] of Object.entries(body)) {
    const ref = byIdRef(schema, name);
    if (ref === null) attributes[name] = value;
    else relationships[name] = { data: value === null ? null : { type: ref.type, id: value } };
  }
  return call(request, 'POST', `/api/${type}`, { data: { type, attributes, relationships } });
}

/** Deletes what a create made (a refused create made nothing). */
async function undo(request: APIRequestContext, type: string, result: ApiResult): Promise<void> {
  if (result.status !== 201) return;
  const id = resourceOf(result).id;
  if (type === 'currencies') {
    await deactivateCurrency(request, id);
    return;
  }
  if (type === 'analytics-schemas') {
    // The fixture establishes that analytics is off; a blocked declaration publishes nothing.
    await expect.poll(async () => {
      const read = await call(request, 'GET', `/api/${type}/${id}`);
      expect(read.status, show(read)).toBe(200);
      return resourceOf(read).attributes.status;
    }).toBe('blocked');
  }
  await call(request, 'DELETE', `/api/${type}/${id}?confirmDestructive=true`);
}

test.describe('the validator agrees with the schema', forSlice('p2/08'), () => {
  test('each schema constraint is refused at its pointer', async ({ request }) => {
    for (const t of (await configTypes(request)).filter((c) => !c.readOnly)) {
      const builder = builders[t.name];
      expect(builder, `builder for ${t.name}`).toBeDefined();
      const prepared: Prepared | null = await builder.prepare(request);
      if (prepared === null) continue;
      try {
        const schema = await schemaOf(request, t.name);
        for (const v of violations(t.name, schema)) {
          const body = prepared.body();
          v.apply(body);
          const result = await post(request, t.name, body);
          await undo(request, t.name, result);
          await test.step(`${t.name}.${v.property}: ${v.what}`, async () => {
            expectErrorAt(result, 400, pointerOf(schema, v.property));
          });
        }
      } finally {
        await prepared.cleanup();
      }
    }
  });

  test("the builder's body is accepted and becomes an item of the type", async ({ request }) => {
    // The cumulative gate walks every writable type of the installed distribution and creates
    // and cleans up its dependencies. A later distribution can require hundreds of requests.
    // Keep the individual HTTP timeouts and the suite deadline; give this aggregate case the
    // same ten-minute bound as the exhaustive config-items case in items.spec.ts.
    test.setTimeout(600_000);
    for (const t of (await configTypes(request)).filter((c) => !c.readOnly)) {
      await test.step(t.name, async () => {
        const prepared = await builders[t.name]?.prepare(request);
        if (prepared === undefined || prepared === null) return;
        try {
          const before = await itemCount(request, t.name, { provenance: 'tenant' });
          const result = await post(request, t.name, prepared.body());
          expect(result.status, `${t.name}: ${show(result)}`).toBe(201);
          expect(await itemCount(request, t.name, { provenance: 'tenant' }), `${t.name}: one more tenant item`).toBe(before + 1);
          await undo(request, t.name, result);
          if (t.name === 'llm-prompts') {
            const body = prepared.body();
            delete body.version;
            const allocated = await post(request, t.name, body);
            expect(allocated.status, show(allocated)).toBe(201);
            const stored = await call(request, 'GET', `/api/llm-prompts/${resourceOf(allocated).id}`);
            expect(stored.status, show(stored)).toBe(200);
            expect(resourceOf(stored).attributes.version).toBe(1);
            await undo(request, t.name, allocated);
          }
        } finally {
          await prepared.cleanup();
        }
      });
    }
  });

  test('a readOnly property is refused', async ({ request }) => {
    for (const t of (await configTypes(request)).filter((c) => !c.readOnly)) {
      const prepared = await builders[t.name]?.prepare(request);
      if (prepared === undefined || prepared === null) continue;
      try {
        const schema = await schemaOf(request, t.name);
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

  test('an unknown attribute is refused (C16)', async ({ request }) => {
    for (const t of (await configTypes(request)).filter((c) => !c.readOnly)) {
      const prepared = await builders[t.name]?.prepare(request);
      if (prepared === undefined || prepared === null) continue;
      try {
        const result = await post(request, t.name, { ...prepared.body(), zzUnknownP208: 1 });
        await undo(request, t.name, result);
        expectErrorAt(result, 400, '/data/attributes/zzUnknownP208', 'unknownAttribute');
      } finally {
        await prepared.cleanup();
      }
    }
  });
});
