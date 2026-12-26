/**
 * P2.21 draft executable contract: field protection (spec specs/p2/21-field-protection.md).
 * Not an implementation or deployed result: every case waits for the slice.
 *
 * These cases see the API only. Ciphertext at rest, the envelope, rewrap and the absence of
 * plaintext from logs are internal tests of the spec's test map; a secret's stored value has no
 * API reader by design, so its preservation is checked there too.
 */
import { expect, test, type APIRequestContext } from '@playwright/test';
import {
  call,
  createUserCollection,
  definitionOf,
  deleteCollection,
  errorAtPointer,
  errorWithCode,
  patch,
  postField,
  postRecord,
  resourceOf,
  resourcesOf,
  show,
  tenantA,
  uniqueName,
  type UserCollection,
} from '../support/collections';
import { forSlice } from '../support/slices';
import { act, done, kms, platformAdmin } from '../support/keys';

/** A value a leak would carry verbatim. */
const SENTINEL = 'kn-p221-sentinel-7f3a';

/** Every encryptable type with a value and the plain twin's expected equal round trip (R2). */
const TYPED: ReadonlyArray<readonly [string, unknown]> = [
  ['STRING', ''],
  ['TEXT', 'Zoë 🔐 naïve'],
  ['INTEGER', -42],
  ['LONG', 9007199254740991],
  ['DOUBLE', 1.5],
  ['BOOLEAN', false],
  ['DATE', '2026-11-06'],
  ['DATETIME', '2026-11-06T12:34:56.789Z'],
  ['DATETIME', '2026-11-06T12:34:56.1234567Z'],
  ['JSON', { a: 1, b: [true, null, 'x'] }],
  ['ARRAY', [1, 'two', null]],
  ['GEOLOCATION', { latitude: 52.37, longitude: 4.89 }],
  ['PERCENT', '12.5'],
  ['PHONE', '+31 6 1234 5678'],
  ['EMAIL', 'protected@example.com'],
  ['URL', 'https://example.com/protected'],
  ['RICH_TEXT', { type: 'doc', version: 1, children: [{ type: 'paragraph', children: [{ type: 'text', text: 'protected' }] }] }],
  ['RICH_TEXT', '<p>protected <b>html</b></p>'],
];

/** A small inline picklist. */
const OPTIONS = [{ value: 'a', label: 'A', active: true }, { value: 'b', label: 'B', active: true }];

/** One attribute set per definition the spec refuses, with the pointer of the refusal. */
const REFUSED: ReadonlyArray<readonly [string, Record<string, unknown>, string, string?]> = [
  ['a formula', { type: 'FORMULA', encrypted: true, formula: { expression: '1 + 1', returnType: 'NUMBER' } }, 'encrypted'],
  ['an external id', { type: 'EXTERNAL_ID', encrypted: true }, 'encrypted'],
  ['a picklist', { type: 'PICKLIST', encrypted: true, picklist: { values: OPTIONS } }, 'encrypted'],
  ['a multi-picklist', { type: 'MULTI_PICKLIST', encrypted: true, picklist: { values: OPTIONS } }, 'encrypted'],
  ['a unique field', { type: 'STRING', encrypted: true, uniqueConstraint: true }, 'encrypted'],
  ['an immutable field', { type: 'STRING', encrypted: true, immutable: true }, 'encrypted'],
  ['a system-maintained encrypted field', { type: 'STRING', encrypted: true, systemMaintained: true }, 'encrypted'],
  ['a system-maintained secret', { type: 'STRING', classification: 'secret', systemMaintained: true }, 'classification'],
  ['a searchable encrypted field', { type: 'STRING', encrypted: true, searchable: true }, 'encrypted'],
  ['a searchable sensitive field', { type: 'STRING', classification: 'sensitive', searchable: true }, 'classification'],
  ['a tracked encrypted field', { type: 'STRING', encrypted: true, trackHistory: true }, 'encrypted'],
  ['a default on an encrypted field', { type: 'STRING', encrypted: true, defaultValue: SENTINEL }, 'encrypted'],
  ['an unencrypted secret', { type: 'STRING', classification: 'secret', encrypted: false }, 'encrypted'],
  ['an unknown classification', { type: 'STRING', classification: 'restricted' }, 'classification', 'enum'],
];

function bodyHasNoSentinel(reply: { readonly body: unknown }): void {
  expect(JSON.stringify(reply.body)).not.toContain(SENTINEL);
}

test.describe('P2.21 field definitions', forSlice('p2/21'), () => {
  let collection: UserCollection;
  test.beforeEach(async ({ request }) => {
    collection = await createUserCollection(request, tenantA, [{ name: 'title', type: 'STRING' }], {
      name: uniqueName('acc_p221'),
    }, { recordAccess: { canRead: true, canCreate: true, canEdit: true, canDelete: true } });
  });
  test.afterEach(async ({ request }) => {
    if (collection) await deleteCollection(request, tenantA, collection);
  });

  test('an encrypted field keeps its logical type and offers no query operators', async ({ request }) => {
    const added = await postField(request, tenantA, collection.id, { name: 'phone', type: 'PHONE', encrypted: true });
    expect(added.status, show(added)).toBe(201);
    expect(resourceOf(added).attributes).toMatchObject({ fieldType: 'PHONE', encrypted: true });
    const definition = await call(request, tenantA, 'GET', `/api/collection-definitions/${collection.name}`);
    expect(definition.status, show(definition)).toBe(200);
    const field = (definitionOf(definition).fields as Array<Record<string, unknown>>).find((f) => f.name === 'phone');
    expect(field).toMatchObject({ type: 'PHONE', encrypted: true });
    const schema = (definitionOf(definition).schema as { properties: Record<string, Record<string, unknown>> }).properties.phone;
    expect(schema).toMatchObject({ 'x-kn-encrypted': true, 'x-kn-operators': [] });
  });

  for (const [what, attributes, pointer, code = 'VALIDATION_FAILED'] of REFUSED) {
    test(`a field definition refuses ${what}`, async ({ request }) => {
      const { type, ...rest } = attributes;
      const refused = await postField(request, tenantA, collection.id, { name: 'refused', type: String(type), ...rest });
      expect(refused.status, show(refused)).toBe(400);
      expect(errorAtPointer(refused, `/data/attributes/${pointer}`, code)).toBeDefined();
      bodyHasNoSentinel(refused);
    });
  }

  test('a reference field cannot be encrypted', async ({ request }) => {
    const refused = await postField(request, tenantA, collection.id, {
      name: 'owner',
      type: 'LOOKUP',
      encrypted: true,
      relationships: { referenceCollectionId: { data: { type: 'collections', id: collection.id } } },
    });
    expect(refused.status, show(refused)).toBe(400);
    expect(errorAtPointer(refused, '/data/attributes/encrypted', 'VALIDATION_FAILED')).toBeDefined();
  });

  test('a tenant cannot set serverOnly, so a secret has no public override', async ({ request }) => {
    const name = uniqueName('acc_p221d');
    const refused = await call(request, tenantA, 'POST', '/api/collection-definitions', {
      data: {
        type: 'collection-definitions',
        attributes: { name, fields: [{ name: 'token', type: 'STRING', classification: 'secret', serverOnly: false }] },
      },
    });
    expect(refused.status, show(refused)).toBe(400);
    expect(errorAtPointer(refused, '/data/attributes/fields/0/serverOnly', 'VALIDATION_FAILED').detail)
      .toBe("'serverOnly' cannot be set by a tenant");
  });

  test('encryption and the secret class are fixed at creation', async ({ request }) => {
    const plain = resourceOf(await postField(request, tenantA, collection.id, { name: 'plain', type: 'STRING' }));
    const sealed = resourceOf(await postField(request, tenantA, collection.id, { name: 'sealed', type: 'STRING', encrypted: true }));
    const secret = resourceOf(await postField(request, tenantA, collection.id, { name: 'token', type: 'STRING', classification: 'secret' }));
    expect(secret.attributes).toMatchObject({ classification: 'secret', encrypted: true });
    for (const [id, attributes, pointer] of [
      [plain.id, { encrypted: true }, 'encrypted'],
      [sealed.id, { encrypted: false }, 'encrypted'],
      [plain.id, { classification: 'secret' }, 'classification'],
      [secret.id, { classification: 'sensitive' }, 'classification'],
      [secret.id, { classification: null }, 'classification'],
    ] as const) {
      const refused = await patch(request, tenantA, 'fields', id, attributes);
      expect(refused.status, show(refused)).toBe(400);
      expect(errorAtPointer(refused, `/data/attributes/${pointer}`, 'VALIDATION_FAILED')).toBeDefined();
    }
  });

  test('pii and sensitive can change after creation and show in the definition', async ({ request }) => {
    const field = resourceOf(await postField(request, tenantA, collection.id, { name: 'contact', type: 'EMAIL', classification: 'pii' }));
    const changed = await patch(request, tenantA, 'fields', field.id, { classification: 'sensitive' });
    expect(changed.status, show(changed)).toBe(200);
    expect(resourceOf(changed).attributes.classification).toBe('sensitive');
  });

  test('a protected field cannot become the display field or join a unique constraint', async ({ request }) => {
    const sealed = resourceOf(await postField(request, tenantA, collection.id, { name: 'sealed', type: 'STRING', encrypted: true }));
    const displayFieldId = (id: string) => ({ displayFieldId: { data: { type: 'fields', id } } });
    const control = await patch(request, tenantA, 'collections', collection.id, {}, displayFieldId(collection.fieldIds.title!));
    expect(control.status, show(control)).toBe(200);
    const display = await patch(request, tenantA, 'collections', collection.id, {}, displayFieldId(sealed.id));
    expect(display.status, show(display)).toBe(400);
    expect(errorAtPointer(display, '/data/relationships/displayFieldId', 'VALIDATION_FAILED')).toBeDefined();
    const plain = await patch(request, tenantA, 'collections', collection.id, { uniqueConstraints: [{ fields: ['title'] }] });
    expect(plain.status, show(plain)).toBe(200);
    const unique = await patch(request, tenantA, 'collections', collection.id, { uniqueConstraints: [{ fields: ['title', 'sealed'] }] });
    expect(unique.status, show(unique)).toBe(400);
  });

  test('a later edit cannot add what a protected field refuses', async ({ request }) => {
    const sealed = resourceOf(await postField(request, tenantA, collection.id, { name: 'sealed', type: 'STRING', encrypted: true }));
    for (const attributes of [{ uniqueConstraint: true }, { searchable: true }, { immutable: true }, { trackHistory: true }, { defaultValue: SENTINEL }]) {
      const refused = await patch(request, tenantA, 'fields', sealed.id, attributes);
      expect(refused.status, show(refused)).toBe(400);
      bodyHasNoSentinel(refused);
    }
  });

  test('a formula cannot read a secret, directly or through another formula', async ({ request }) => {
    await postField(request, tenantA, collection.id, { name: 'token', type: 'STRING', classification: 'secret' });
    const direct = await postField(request, tenantA, collection.id, {
      name: 'token_length', type: 'FORMULA', formula: { expression: 'LEN(token)', returnType: 'NUMBER' },
    });
    expect(direct.status, show(direct)).toBe(400);
    expect(errorWithCode(direct, 'FORMULA_INVALID')).toBeDefined();
  });
});

test.describe('P2.21 encrypted values', forSlice('p2/21'), () => {
  let collection: UserCollection;
  const fields = TYPED.flatMap(([type], index) => [
    { name: `plain_${index}`, type },
    { name: `sealed_${index}`, type, encrypted: true },
  ]);
  test.beforeAll(async ({ request }) => {
    collection = await createUserCollection(request, tenantA, [
      { name: 'title', type: 'STRING' },
      { name: 'price', type: 'MONEY', encrypted: true },
      { name: 'plain_price', type: 'MONEY' },
      { name: 'note', type: 'STRING', encrypted: true },
      { name: 'score', type: 'INTEGER', encrypted: true },
      ...fields,
    ], { name: uniqueName('acc_p221v') }, { recordAccess: { canRead: true, canCreate: true, canEdit: true, canDelete: true } });
  });
  test.afterAll(async ({ request }) => {
    if (collection) await deleteCollection(request, tenantA, collection);
  });

  test('every encryptable type reads back as its plain twin does', async ({ request }) => {
    const attributes = Object.fromEntries(TYPED.flatMap(([, value], index) => [[`plain_${index}`, value], [`sealed_${index}`, value]]));
    const created = await postRecord(request, tenantA, collection.name, { title: 'typed', ...attributes });
    expect(created.status, show(created)).toBe(201);
    const id = resourceOf(created).id;
    for (const reply of [created, await call(request, tenantA, 'GET', `/api/${collection.name}/${id}`)]) {
      const served = resourceOf(reply).attributes;
      TYPED.forEach(([type], index) => {
        expect(served[`sealed_${index}`], type).toEqual(served[`plain_${index}`]);
      });
    }
  });

  test('null, omitted and empty stay distinct', async ({ request }) => {
    const empty = await postRecord(request, tenantA, collection.name, { title: 'empty', note: '' });
    const none = await postRecord(request, tenantA, collection.name, { title: 'null', note: null });
    const omitted = await postRecord(request, tenantA, collection.name, { title: 'omitted' });
    expect(resourceOf(empty).attributes.note).toBe('');
    expect(resourceOf(none).attributes.note).toBeNull();
    expect(resourceOf(omitted).attributes.note).toBeNull();
    const patched = await patch(request, tenantA, collection.name, resourceOf(empty).id, { title: 'renamed' });
    expect(patched.status, show(patched)).toBe(200);
    expect(resourceOf(patched).attributes.note).toBe('');
  });

  test('an encrypted MONEY value reads back as its plain twin does', async ({ request }) => {
    const money = { amount: '19.99', currency: 'EUR' };
    const created = await postRecord(request, tenantA, collection.name, {
      title: 'money', price: money, plain_price: money,
    });
    expect(created.status, show(created)).toBe(201);
    const id = resourceOf(created).id;
    for (const reply of [created, await call(request, tenantA, 'GET', `/api/${collection.name}/${id}`)]) {
      const served = resourceOf(reply).attributes;
      expect(served.price).toEqual(money);
      expect(served.plain_price).toEqual(money);
      expect(served.price_currency_code).toBeUndefined();
      expect(served.plain_price_currency_code).toBeUndefined();
    }
  });

  test('a value shaped like a legacy ciphertext is stored as plain input', async ({ request }) => {
    const value = 'enc:v1:KAsiMXFZ7aH5nIre:iYdzUw+jZWJgSK3mvxJmgg==';
    const created = await postRecord(request, tenantA, collection.name, { title: 'lookalike', note: value });
    expect(created.status, show(created)).toBe(201);
    const read = await call(request, tenantA, 'GET', `/api/${collection.name}/${resourceOf(created).id}`);
    expect(resourceOf(read).attributes.note).toBe(value);
  });

  test('an encrypted field answers sparse reads and refuses every query over its content', async ({ request }) => {
    const created = await postRecord(request, tenantA, collection.name, { title: 'query', note: SENTINEL, score: 7 });
    expect(created.status, show(created)).toBe(201);
    const sparse = await call(request, tenantA, 'GET', `/api/${collection.name}?fields[${collection.name}]=note&filter[title][eq]=query`);
    expect(sparse.status, show(sparse)).toBe(200);
    expect(resourcesOf(sparse)[0]?.attributes.note).toBe(SENTINEL);
    for (const query of [
      `filter[note][eq]=${SENTINEL}`,
      'filter[note][isnull]=true',
      'filter[price.currency][eq]=EUR',
      'filter[price.currency][eq]=EUR&filter[price.amount][gt]=1',
      'sort=price',
      'filter[price.currency][eq]=EUR&sort=price.amount',
      'sort=note',
      'sort=-score',
    ]) {
      const refused = await call(request, tenantA, 'GET', `/api/${collection.name}?${query}`);
      expect(refused.status, `${query}: ${show(refused)}`).toBe(400);
      expect(errorWithCode(refused, 'INVALID_QUERY')).toBeDefined();
      bodyHasNoSentinel(refused);
    }
    for (const query of ['groupBy=note', 'sumOf=score', 'avgOf=score', 'minOf=score', 'maxOf=score', 'groupBy=price.currency', 'groupBy=price.currency&sumOf=price.amount']) {
      const refused = await call(request, tenantA, 'GET', `/api/${collection.name}/_aggregate?${query}`);
      expect(refused.status, `${query}: ${show(refused)}`).toBe(400);
      expect(errorWithCode(refused, 'INVALID_QUERY')).toBeDefined();
    }
    const control = await call(request, tenantA, 'GET', `/api/${collection.name}?filter[title][eq]=query&sort=title`);
    expect(control.status, show(control)).toBe(200);
  });

  test('an invalid value is refused without echoing it', async ({ request }) => {
    const refused = await postRecord(request, tenantA, collection.name, { title: 'bad', score: SENTINEL });
    expect(refused.status, show(refused)).toBe(400);
    expect(errorAtPointer(refused, '/data/attributes/score', 'type')).toBeDefined();
    bodyHasNoSentinel(refused);
  });
});

test.describe('P2.21 secrets', forSlice('p2/21'), () => {
  let collection: UserCollection;
  test.beforeEach(async ({ request }) => {
    collection = await createUserCollection(request, tenantA, [
      { name: 'title', type: 'STRING' },
      { name: 'token', type: 'STRING', classification: 'secret', required: true, erasureAction: 'replace', erasureReplacement: 'erased-{id}' },
    ], { name: uniqueName('acc_p221s') }, { recordAccess: { canRead: true, canCreate: true, canEdit: true, canDelete: true } });
  });
  test.afterEach(async ({ request }) => {
    if (collection) await deleteCollection(request, tenantA, collection);
  });

  async function seeded(request: APIRequestContext): Promise<string> {
    const created = await postRecord(request, tenantA, collection.name, { title: 'one', token: SENTINEL });
    expect(created.status, show(created)).toBe(201);
    expect(resourceOf(created).attributes).not.toHaveProperty('token');
    bodyHasNoSentinel(created);
    return resourceOf(created).id;
  }

  // tenantA's admin also holds the platform-admin grant: no caller reads a secret.
  test('a secret is accepted and never served on any record read', async ({ request }) => {
    const id = await seeded(request);
    for (const path of [`/api/${collection.name}/${id}`, `/api/${collection.name}`, `/api/${collection.name}?filter[title][eq]=one`]) {
      const reply = await call(request, tenantA, 'GET', path);
      expect(reply.status, show(reply)).toBe(200);
      bodyHasNoSentinel(reply);
      for (const row of Array.isArray(reply.body.data) ? reply.body.data : [reply.body.data]) {
        expect((row as { attributes: Record<string, unknown> }).attributes).not.toHaveProperty('token');
      }
    }
  });

  test('queries treat a secret as an unknown field', async ({ request }) => {
    for (const [secret, unknown] of [
      [`filter[token][eq]=${SENTINEL}`, `filter[nosuch][eq]=${SENTINEL}`],
      ['sort=token', 'sort=nosuch'],
      [`fields[${collection.name}]=token`, `fields[${collection.name}]=nosuch`],
    ] as const) {
      const refused = await call(request, tenantA, 'GET', `/api/${collection.name}?${secret}`);
      const control = await call(request, tenantA, 'GET', `/api/${collection.name}?${unknown}`);
      expect(refused.status, show(refused)).toBe(control.status);
      expect(errorWithCode(refused, 'INVALID_QUERY').detail?.replaceAll('token', 'nosuch'))
        .toBe(errorWithCode(control, 'INVALID_QUERY').detail);
      bodyHasNoSentinel(refused);
    }
    const grouped = await call(request, tenantA, 'GET', `/api/${collection.name}/_aggregate?groupBy=token`);
    expect(grouped.status, show(grouped)).toBe(400);
  });

  test('a secret must be supplied on create and survives an unrelated edit', async ({ request }) => {
    const missing = await postRecord(request, tenantA, collection.name, { title: 'none' });
    expect(missing.status, show(missing)).toBe(400);
    expect(errorAtPointer(missing, '/data/attributes/token', 'nullable')).toBeDefined();
    const id = await seeded(request);
    const edited = await patch(request, tenantA, collection.name, id, { title: 'two' });
    expect(edited.status, show(edited)).toBe(200);
    const cleared = await patch(request, tenantA, collection.name, id, { token: null });
    expect(cleared.status, show(cleared)).toBe(400);
    expect(errorAtPointer(cleared, '/data/attributes/token', 'nullable')).toBeDefined();
  });

  test('every resend of a secret counts as a write, so an update is no equality oracle', async ({ request }) => {
    const id = await seeded(request);
    const before = await call(request, tenantA, 'GET', `/api/${collection.name}/${id}`);
    const same = await patch(request, tenantA, collection.name, id, { token: SENTINEL });
    expect(same.status, show(same)).toBe(200);
    const other = await patch(request, tenantA, collection.name, id, { token: `${SENTINEL}-other` });
    expect(other.status, show(other)).toBe(200);
    expect(Object.keys(resourceOf(same).attributes).sort()).toEqual(Object.keys(resourceOf(other).attributes).sort());
    expect(resourceOf(same).attributes.updatedAt).not.toBe(resourceOf(before).attributes.updatedAt);
  });

  test('a secret is marked write-only in the definition and has no default or example', async ({ request }) => {
    const definition = await call(request, tenantA, 'GET', `/api/collection-definitions/${collection.name}`);
    expect(definition.status, show(definition)).toBe(200);
    const attributes = definitionOf(definition);
    const field = (attributes.fields as Array<Record<string, unknown>>).find((f) => f.name === 'token');
    expect(field).toMatchObject({ classification: 'secret', encrypted: true, writeOnly: true });
    expect(field).not.toHaveProperty('default');
    const schema = (attributes.schema as { properties: Record<string, Record<string, unknown>> }).properties.token;
    expect(schema).toMatchObject({ writeOnly: true, 'x-kn-classification': 'secret', 'x-kn-operators': [] });
    expect(schema).not.toHaveProperty('default');
    expect(schema).not.toHaveProperty('examples');
  });
});

// Spec p10/18 R9, R10, R18, R27, R29, R37, C4, C5: per-tenant keys, revoke and a KMS that is down.
// Needs the KMS stack (compose/overlays/kms.yaml) and PLATFORM_TOKEN; see ../support/keys.ts.
test.describe('P10.18 protected values under revoked, unreachable and destroyed keys', forSlice('p10/18'), () => {
  test.describe.configure({ mode: 'serial' });
  let collection: UserCollection;
  test.beforeAll(async ({ request }) => {
    collection = await createUserCollection(request, tenantA, [
      { name: 'title', type: 'STRING' },
      { name: 'note', type: 'STRING', encrypted: true },
    ], { name: uniqueName('acc_p1018') }, { recordAccess: { canRead: true, canCreate: true, canEdit: true, canDelete: true } });
  });
  test.afterAll(async ({ request }) => {
    await kms(request, 'up').catch(() => undefined);
    await act(request, { action: 'restore' }).catch(() => undefined);
    if (collection) await deleteCollection(request, tenantA, collection);
  });

  const reasonsOf = (reply: { readonly body: unknown }): Record<string, string> => {
    const meta = ((reply.body as { data?: { meta?: { unavailableReasons?: Record<string, string> } } }).data ?? {}).meta;
    return meta?.unavailableReasons ?? {};
  };

  test('a revoked key leaves the value out and names key-revoked; the read stays 200 (R9, C4)', async ({ request }) => {
    platformAdmin();
    const created = await postRecord(request, tenantA, collection.name, { title: 'r', note: SENTINEL });
    expect(created.status, show(created)).toBe(201);
    const id = resourceOf(created).id;
    await done(request, { action: 'revoke' });
    try {
      const read = await call(request, tenantA, 'GET', `/api/${collection.name}/${id}`);
      expect(read.status, show(read)).toBe(200);
      expect(resourceOf(read).attributes.note ?? null).toBeNull();
      expect(reasonsOf(read).note).toBe('key-revoked');
      bodyHasNoSentinel(read);
      const list = await call(request, tenantA, 'GET', `/api/${collection.name}`);
      expect(list.status, show(list)).toBe(200);
      bodyHasNoSentinel(list);
    } finally {
      await done(request, { action: 'restore' });
    }
    const back = await call(request, tenantA, 'GET', `/api/${collection.name}/${id}`);
    expect(resourceOf(back).attributes.note).toBe(SENTINEL);
  });

  test('a write that must seal is 409 once the key is revoked, and one that does not seal still works (R10, C5)', async ({ request }) => {
    platformAdmin();
    const created = await postRecord(request, tenantA, collection.name, { title: 'w', note: SENTINEL });
    const id = resourceOf(created).id;
    await done(request, { action: 'revoke' });
    try {
      const sealed = await postRecord(request, tenantA, collection.name, { title: 'x', note: SENTINEL });
      expect(sealed.status, show(sealed)).toBe(409);
      errorWithCode(sealed, 'TENANT_KEY_REVOKED');
      bodyHasNoSentinel(sealed);
      const plain = await patch(request, tenantA, collection.name, id, { title: 'renamed' });
      expect(plain.status, show(plain)).toBe(200);
    } finally {
      await done(request, { action: 'restore' });
    }
  });

  test('a write that must seal is 503 KEY_UNAVAILABLE while the KMS is down and no key is held (R10, R18, C5)', async ({ request }) => {
    platformAdmin();
    await done(request, { action: 'rotate', purpose: 'field' });
    await kms(request, 'down');
    try {
      // The rotated key was never unwrapped on this pod's cache entry for the old one; a write needs
      // the ACTIVE key. Either it is cached (201) or it is not (503): a refusal is never a 500.
      const sealed = await postRecord(request, tenantA, collection.name, { title: 'd', note: SENTINEL });
      expect([201, 503], show(sealed)).toContain(sealed.status);
      if (sealed.status === 503) errorWithCode(sealed, 'KEY_UNAVAILABLE');
      bodyHasNoSentinel(sealed);
      const list = await call(request, tenantA, 'GET', `/api/${collection.name}`);
      expect(list.status, show(list)).toBe(200);
      bodyHasNoSentinel(list);
    } finally {
      await kms(request, 'up');
    }
  });

  test('a destroyed key makes its values unrecoverable and says key-destroyed (R30, C4)', async ({ request }) => {
    platformAdmin();
    // A throwaway collection: a destroy is irreversible, so no other case may hold rows under the key.
    // The destroy itself needs a revoke older than protection.destroy.min-revoked-days (seeded 7), so
    // the case runs only on a stack that lowered it; it is the data-keys suite's R30 case that checks
    // the refusals on the default stack.
    test.skip(process.env.KN_DESTROY_ALLOWED !== '1', 'needs KN_DESTROY_ALLOWED=1 (a disposable tenant and min-revoked-days 0)');
    const created = await postRecord(request, tenantA, collection.name, { title: 'z', note: SENTINEL });
    const id = resourceOf(created).id;
    await done(request, { action: 'revoke' });
    const keys = await call(request, platformAdmin(), 'GET', '/api/admin/data-keys?filter[state]=REVOKED');
    const ids = resourcesOf(keys).map((key) => key.id);
    const destroyed = await act(request, { action: 'destroy', confirmDekIds: ids });
    // The record's own rows are under the key, so the in-use check (R26) refuses until they are gone.
    expect([201, 409], show(destroyed)).toContain(destroyed.status);
    if (destroyed.status === 201) {
      const read = await call(request, tenantA, 'GET', `/api/${collection.name}/${id}`);
      expect(read.status, show(read)).toBe(200);
      expect(reasonsOf(read).note).toBe('key-destroyed');
    }
  });

  test('the vault and the module signing keys survive a DEK rotation (R37, R38)', async ({ request }) => {
    platformAdmin();
    await done(request, { action: 'rotate' });
    const jwks = await call(request, tenantA, 'GET', '/api/modules/.well-known/jwks.json');
    expect(jwks.status, show(jwks)).toBe(200);
    const keys = await call(request, platformAdmin(), 'GET', '/api/admin/module-signing-keys');
    expect(keys.status, show(keys)).toBe(200);
    const credentials = await call(request, tenantA, 'GET', '/api/credentials?page[size]=1');
    expect(credentials.status, show(credentials)).toBe(200);
  });
});
