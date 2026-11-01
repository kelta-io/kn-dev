/**
 * P1.03 — the generic record validator and its error envelope on a user collection
 * (spec: kn-dev/specs/p1/03-kernel-metadata.md, R8–R10, R12–R17).
 *
 * Draft for kn-acceptance `api/`, every test `@contract`: it must pass on today's Kelta first
 * (twice, `make contract-oracle`), then on Kelta Next. Black-box: HTTP only. Status: not yet run.
 * See README.md in this folder (Landing: these merge into `api/tests/errors/validation.spec.ts`).
 *
 * The contract is record CRUD on a user collection and its error envelope (ROADMAP Guiding
 * rule 1; spec Q22). The user collections below are fixtures, not contract: support.ts makes
 * them through the stack's own `collections` and `fields` admin API. Field types are catalog
 * keys, never aliases (the alias is a Kelta Next test, R24).
 *
 *   target    one STRING field `label`; the LOOKUP's target
 *   subject:
 *     title     STRING, required, constraints {maxLength: 10, pattern: "^[A-Z]"}
 *     count     INTEGER, constraints {minValue: 0, maxValue: 100}
 *     ratio     DOUBLE
 *     flag      BOOLEAN
 *     day       DATE
 *     status    STRING, constraints {enumValues: ["draft", "done"]}, defaultValue "draft"
 *     code      STRING, uniqueConstraint
 *     parentId  LOOKUP to target
 *
 * Messages are today's text, which Kelta Next serves unchanged (R9, Q24). A numeric bound is
 * rendered from a double ("Value must be >= 0.0"), as kn-acceptance's
 * `api/tests/errors/validation.spec.ts` records on today's Kelta.
 */
import { test, expect } from '@playwright/test';
import {
  UNKNOWN_ID,
  createUserCollection,
  deleteCollection,
  errorAt,
  errorsOf,
  lookupTo,
  postRecord,
  resourceOf,
  tenantA,
  call,
  type ApiResult,
  type UserCollection,
} from '../support';

const CONTRACT = { tag: '@contract' };

let target: UserCollection | undefined;
let subject: UserCollection | undefined;

test.beforeAll(async ({ request }) => {
  test.setTimeout(180_000);
  target = await createUserCollection(request, tenantA, [{ name: 'label', type: 'STRING' }]);
  subject = await createUserCollection(request, tenantA, [
    { name: 'title', type: 'STRING', required: true, constraints: { maxLength: 10, pattern: '^[A-Z]' } },
    { name: 'count', type: 'INTEGER', constraints: { minValue: 0, maxValue: 100 } },
    { name: 'ratio', type: 'DOUBLE' },
    { name: 'flag', type: 'BOOLEAN' },
    { name: 'day', type: 'DATE' },
    { name: 'status', type: 'STRING', constraints: { enumValues: ['draft', 'done'] }, defaultValue: 'draft' },
    { name: 'code', type: 'STRING', uniqueConstraint: true },
    { name: 'parentId', type: 'LOOKUP', relationshipName: 'parent', relationships: lookupTo(target.id) },
  ]);
});

test.afterAll(async ({ request }) => {
  if (subject !== undefined) await deleteCollection(request, tenantA, subject.id);
  if (target !== undefined) await deleteCollection(request, tenantA, target.id);
});

function subjectName(): string {
  expect(subject, 'fixture collection').toBeDefined();
  return (subject as UserCollection).name;
}

function create(request: Parameters<typeof postRecord>[0], attributes: Record<string, unknown>): Promise<ApiResult> {
  return postRecord(request, tenantA, subjectName(), attributes);
}

function patch(
  request: Parameters<typeof postRecord>[0],
  id: string,
  attributes: Record<string, unknown>,
): Promise<ApiResult> {
  const name = subjectName();
  return call(request, tenantA, 'PATCH', `/api/${name}/${id}`, { data: { type: name, id, attributes } });
}

/** Every entry is a validation error of the 400 envelope (R10). */
function expectValidationEnvelope(result: ApiResult, count: number): void {
  expect(result.status, JSON.stringify(result.body)).toBe(400);
  const errors = errorsOf(result);
  expect(errors, JSON.stringify(result.body)).toHaveLength(count);
  for (const error of errors) {
    expect(error.status).toBe('400');
    expect(error.title).toBe('Validation Error');
  }
}

test.describe('P1.03 record validation (contract)', () => {
  test('several invalid fields give several errors', CONTRACT, async ({ request }) => {
    // R8: every field's errors come back together.
    const both = await create(request, { count: 500 });
    expectValidationEnvelope(both, 2);
    expect(errorAt(both, 'title', 'nullable').detail).toBe('Field is required');
    expect(errorAt(both, 'count', 'maxValue').detail).toBe('Value must be <= 100.0');

    // R8: a null value stops after the required check; a type error stops before the rules.
    const shortCircuits = await create(request, { title: null, count: 'x' });
    expectValidationEnvelope(shortCircuits, 2);
    errorAt(shortCircuits, 'title', 'nullable');
    errorAt(shortCircuits, 'count', 'type');

    // R8: on update only the fields in the body are checked (title is required but absent).
    const created = await create(request, { title: 'Abc' });
    expect(created.status, JSON.stringify(created.body)).toBe(201);
    const updated = await patch(request, resourceOf(created).id, { count: 500 });
    expectValidationEnvelope(updated, 1);
    errorAt(updated, 'count', 'maxValue');
  });

  test('each error carries code, pointer and requestId', CONTRACT, async ({ request }) => {
    // R10: one error object per problem, sharing the request's id.
    const result = await create(request, { title: 'abc', count: -1 });
    expectValidationEnvelope(result, 2);
    for (const error of errorsOf(result)) {
      expect(error.code).toBeTruthy();
      expect(error.source?.pointer).toMatch(/^\/data\/attributes\/[A-Za-z][A-Za-z0-9_]*$/);
      expect(typeof error.meta?.requestId).toBe('string');
      expect(String(error.meta?.requestId)).not.toBe('');
    }
    expect(new Set(errorsOf(result).map((error) => error.meta?.requestId)).size).toBe(1);
    expect(errorAt(result, 'title', 'pattern').detail).toBe('Value does not match required pattern');
    expect(errorAt(result, 'count', 'minValue').detail).toBe('Value must be >= 0.0');
  });

  test('an enum value outside the list is refused', CONTRACT, async ({ request }) => {
    const result = await create(request, { title: 'Abc', status: 'nope' });
    expectValidationEnvelope(result, 1);
    expect(errorAt(result, 'status', 'enum').detail).toBe('Value must be one of: draft, done');
  });

  test('a too-long value is refused', CONTRACT, async ({ request }) => {
    const result = await create(request, { title: 'Abcdefghijkl' });
    expectValidationEnvelope(result, 1);
    expect(errorAt(result, 'title', 'maxLength').detail).toBe('Length must be <= 10');
  });

  test('wrong value types are refused per type', CONTRACT, async ({ request }) => {
    // R12
    const result = await create(request, { title: 'Abc', count: 'abc', ratio: 'x', flag: 'yes', day: 'not-a-date' });
    expectValidationEnvelope(result, 4);
    expect(errorAt(result, 'count', 'type').detail).toBe('Invalid type, expected INTEGER');
    expect(errorAt(result, 'ratio', 'type').detail).toBe('Invalid type, expected DOUBLE');
    expect(errorAt(result, 'flag', 'type').detail).toBe('Invalid type, expected BOOLEAN');
    expect(errorAt(result, 'day', 'type').detail).toBe('Invalid type, expected DATE');
  });

  test('numeric and boolean strings are coerced', CONTRACT, async ({ request }) => {
    // R13
    const result = await create(request, { title: 'Abc', count: '42', ratio: '1.5', flag: ' TRUE ' });
    expect(result.status, JSON.stringify(result.body)).toBe(201);
    const record = resourceOf(result);
    expect(record.attributes.count).toBe(42);
    expect(record.attributes.ratio).toBe(1.5);
    expect(record.attributes.flag).toBe(true);

    const integral = await create(request, { title: 'Abc', count: '10.0', flag: 'false' });
    expect(integral.status, JSON.stringify(integral.body)).toBe(201);
    expect(resourceOf(integral).attributes.count).toBe(10);
    expect(resourceOf(integral).attributes.flag).toBe(false);
  });

  test('defaults fill absent fields', CONTRACT, async ({ request }) => {
    // R14
    const result = await create(request, { title: 'Abc' });
    expect(result.status, JSON.stringify(result.body)).toBe(201);
    expect(resourceOf(result).attributes.status).toBe('draft');
  });

  test('a duplicate unique value is refused', CONTRACT, async ({ request }) => {
    // R15
    const first = await create(request, { title: 'Abc', code: 'U1' });
    expect(first.status, JSON.stringify(first.body)).toBe(201);
    const second = await create(request, { title: 'Abc', code: 'U1' });
    expectValidationEnvelope(second, 1);
    expect(errorAt(second, 'code', 'unique').detail).toBe('Value must be unique');
    const own = await patch(request, resourceOf(first).id, { code: 'U1' });
    expect(own.status, `the record itself does not count: ${JSON.stringify(own.body)}`).toBe(200);
  });

  test('an unresolved reference is refused with meta', CONTRACT, async ({ request }) => {
    // R16
    const targetName = (target as UserCollection).name;
    const result = await create(request, { title: 'Abc', parentId: UNKNOWN_ID });
    expectValidationEnvelope(result, 1);
    const error = errorAt(result, 'parentId', 'reference');
    expect(error.detail).toBe(
      `Referenced record '${UNKNOWN_ID}' does not exist in collection '${targetName}' (field parentId)`,
    );
    expect(error.meta).toMatchObject({ field: 'parentId', value: UNKNOWN_ID, targetCollection: targetName });
  });

  test('an unknown attribute is ignored', CONTRACT, async ({ request }) => {
    // R17
    const result = await create(request, { title: 'Abc', noSuchField: 1 });
    expect(result.status, JSON.stringify(result.body)).toBe(201);
    expect(Object.keys(resourceOf(result).attributes)).not.toContain('noSuchField');
  });
});
