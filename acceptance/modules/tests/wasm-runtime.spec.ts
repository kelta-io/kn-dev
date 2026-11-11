/**
 * Spec p4/11: the wasm runtime. A module's `runtime: wasm` hook and validator run inside the
 * write, under fuel, a memory cap and a deadline, with only the host functions they declare.
 *
 * Every case needs slice p4/11 and, to fetch and install the stub module, slices p4/01, p4/02 and
 * p4/03 (spec p4/11 §1). The stub's behaviors key on the written record's `name` (spec p4/11 → The
 * conformance stub); support/wasm.ts serves, fetches and installs it.
 */
import type { APIRequestContext } from '@playwright/test';

import { admin, call, errorsOf, expectError, need, resourceOf, resourcesOf, show, tenantB } from '../support/api';
import { forSlice, sliceBuilt } from '../support/slices';
import { expect, test } from '../support/test';
import {
  dropScratch,
  fetchAndInstall,
  fetchVersion,
  recordsNamed,
  scratchCollection,
  serveStubModule,
  setEnabled,
  STUB,
  uninstall,
  versionsOf,
  writeRecord,
  type Install,
  type Scratch,
  type StubModule,
} from '../support/wasm';
import { sha256Hex } from '../support/module-fixture.mjs';

test.describe('P4.11 the wasm runtime', forSlice('p4/11'), () => {
  test.describe.configure({ mode: 'serial' });
  test.skip(
    !sliceBuilt('p4/01') || !sliceBuilt('p4/02') || !sliceBuilt('p4/03'),
    'needs slices p4/01, p4/02 and p4/03 to fetch and install the stub module',
  );

  let hooked: Scratch | null = null;
  let readable: Scratch | null = null;
  let install: Install | null = null;
  let stub: StubModule | null = null;
  let context: APIRequestContext | null = null;

  test.beforeAll(async ({ playwright, moduleFixture }) => {
    test.setTimeout(180_000);
    context = await playwright.request.newContext();
    hooked = await scratchCollection(context, admin);
    readable = await scratchCollection(context, admin);
    stub = serveStubModule(moduleFixture.space('wasm-runtime'), { collection: hooked.name, readable: readable.name });
    install = await fetchAndInstall(context, admin, stub);
  });

  test.afterAll(async () => {
    if (context === null) return;
    await uninstall(context, admin, install);
    await dropScratch(context, admin, hooked);
    await dropScratch(context, admin, readable);
    await context.dispose();
  });

  function names(): { collection: string; module: string } {
    if (hooked === null || stub === null) throw new Error('the stub module was not installed');
    return { collection: hooked.name, module: stub.id };
  }

  test('a hook allows a write', async ({ request }) => {
    const { collection } = names();
    const written = await writeRecord(request, admin, collection, { name: 'allow' });
    expect(written.status, show(written)).toBe(201);
    expect(resourceOf(written).attributes.name).toBe('allow');
  });

  test("a hook's change is stored", async ({ request }) => {
    const { collection } = names();
    const written = await writeRecord(request, admin, collection, { name: 'change' });
    expect(written.status, show(written)).toBe(201);
    const read = await call(request, admin, 'GET', `/api/${collection}/${resourceOf(written).id}`);
    expect(read.status, show(read)).toBe(200);
    expect(resourceOf(read).attributes.note).toBe('set by the stub');
  });

  test('a hook rejects a write with its message, and nothing is stored', async ({ request }) => {
    const { collection, module } = names();
    const written = await writeRecord(request, admin, collection, { name: 'reject' });
    const error = expectError(written, 422, 'MODULE_REJECTED', '/data/attributes/name');
    expect(error.detail).toBe('The stub rejects this record');
    expect(error.meta?.module).toBe(module);
    expect(error.meta?.capability).toBe('stub-hook');
    expect(error.meta?.moduleCode).toBe('STUB_REJECTED');
    expect(await recordsNamed(request, admin, collection, 'reject')).toEqual([]);
  });

  test("a hook's conflict is 409", async ({ request }) => {
    const { collection, module } = names();
    const written = await writeRecord(request, admin, collection, { name: 'conflict' });
    const error = expectError(written, 409, 'MODULE_CONFLICT');
    expect(error.meta?.module).toBe(module);
    expect(await recordsNamed(request, admin, collection, 'conflict')).toEqual([]);
  });

  test("a validator's problem is answered at its field", async ({ request }) => {
    const { collection } = names();
    const written = await writeRecord(request, admin, collection, { name: 'allow', code: 'bad' });
    const error = expectError(written, 422, 'MODULE_REJECTED', '/data/attributes/code');
    expect(error.meta?.capability).toBe('stub-validator');
  });

  test('a before-delete hook keeps a record', async ({ request }) => {
    const { collection } = names();
    const written = await writeRecord(request, admin, collection, { name: 'keep' });
    expect(written.status, show(written)).toBe(201);
    const id = resourceOf(written).id;
    const deleted = await call(request, admin, 'DELETE', `/api/${collection}/${id}`);
    expectError(deleted, 422, 'MODULE_REJECTED');
    const read = await call(request, admin, 'GET', `/api/${collection}/${id}`);
    expect(read.status, show(read)).toBe(200);
  });

  test('an endless loop is stopped by fuel, and other requests are unaffected', async ({ request }) => {
    test.setTimeout(60_000);
    const { collection } = names();
    // Four looping writes at once (below the tenant's wasm and request shares), and beside them a
    // read and a write that the hook allows. `reason` tells fuel from the deadline; how long each
    // took is kn-core's to test on a controlled runtime (spec p4/11 §6).
    const loops = Array.from({ length: 4 }, () => writeRecord(request, admin, collection, { name: 'loop' }));
    const read = call(request, admin, 'GET', `/api/${collection}?page[size]=1`);
    const allowed = writeRecord(request, admin, collection, { name: 'allow' });
    const [readDone, allowedDone, ...loopsDone] = await Promise.all([read, allowed, ...loops]);
    for (const looped of loopsDone) {
      const error = expectError(looped, 422, 'MODULE_FAILED');
      expect(error.meta?.reason, show(looped)).toBe('fuel');
    }
    expect(readDone.status, show(readDone)).toBe(200);
    expect(allowedDone.status, show(allowedDone)).toBe(201);
    expect(await recordsNamed(request, admin, collection, 'loop')).toEqual([]);
  });

  test("another tenant's writes pass while a hook loops", async ({ request }) => {
    test.setTimeout(60_000);
    const other = need(tenantB, 'needs TENANT_B_BASE_URL and TENANT_B_TOKEN');
    const { collection } = names();
    const own = await scratchCollection(request, other);
    try {
      const loops = Array.from({ length: 4 }, () => writeRecord(request, admin, collection, { name: 'loop' }));
      const writes = Array.from({ length: 3 }, () => writeRecord(request, other, own.name, { name: 'loop' }));
      const results = await Promise.all([...writes, ...loops]);
      for (const written of results.slice(0, writes.length)) {
        expect(written.status, show(written)).toBe(201);
      }
      for (const looped of results.slice(writes.length)) {
        expect(expectError(looped, 422, 'MODULE_FAILED').meta?.reason, show(looped)).toBe('fuel');
      }
    } finally {
      await dropScratch(request, other, own);
    }
  });

  test('a memory bomb is capped, and the next write passes', async ({ request }) => {
    const { collection } = names();
    const bomb = await writeRecord(request, admin, collection, { name: 'bomb' });
    const error = expectError(bomb, 422, 'MODULE_FAILED');
    expect(error.meta?.reason, show(bomb)).toBe('memory');
    const next = await writeRecord(request, admin, collection, { name: 'allow' });
    expect(next.status, show(next)).toBe(201);
  });

  test('a recursion without end is a stack failure', async ({ request }) => {
    const { collection } = names();
    const deep = await writeRecord(request, admin, collection, { name: 'deep' });
    expect(expectError(deep, 422, 'MODULE_FAILED').meta?.reason, show(deep)).toBe('stack');
    expect(await recordsNamed(request, admin, collection, 'deep')).toEqual([]);
  });

  test("a trap answers a static error without the guest's text", async ({ request }) => {
    const { collection, module } = names();
    const trapped = await writeRecord(request, admin, collection, { name: 'trap' });
    const error = expectError(trapped, 422, 'MODULE_FAILED');
    expect(error.meta?.reason, show(trapped)).toBe('trap');
    expect(error.detail).toBe(`Module '${module}' could not check this write`);
    expect(JSON.stringify(trapped.body)).not.toContain('stub panic');
    expect(JSON.stringify(trapped.body)).not.toContain('panicked');
  });

  test('a problem at a field the collection lacks is an invalid verdict', async ({ request }) => {
    const { collection } = names();
    const written = await writeRecord(request, admin, collection, { name: 'bad-verdict' });
    const error = expectError(written, 422, 'MODULE_FAILED');
    expect(error.meta?.reason, show(written)).toBe('invalid-verdict');
    expect(error.source, show(written)).toBeUndefined();
    expect(await recordsNamed(request, admin, collection, 'bad-verdict')).toEqual([]);
  });

  test('a component whose digest mismatches is refused', async ({ request, moduleFixture }) => {
    const { collection } = names();
    const wrong = serveStubModule(moduleFixture.space('wasm-digest'), {
      collection,
      sha256: sha256Hex('these are not the component bytes'),
    });
    // Slice p4/01's fetch checks every pinned file's digest and stores nothing on a mismatch.
    const fetched = await fetchVersion(request, admin, wrong.url);
    const error = expectError(fetched, 422, 'MODULE_DIGEST_MISMATCH');
    expect(error.meta?.file, show(fetched)).toBe(wrong.codePath);
    expect(await versionsOf(request, admin, wrong.id)).toEqual([]);
  });

  test('a component that imports sockets is refused', async ({ request, moduleFixture }) => {
    const { collection } = names();
    const network = serveStubModule(moduleFixture.space('wasm-net'), { collection, file: STUB.network });
    // The fetch runs the component check after the digest and stores nothing it refuses.
    const fetched = await fetchVersion(request, admin, network.url);
    const error = expectError(fetched, 422, 'INVALID_WASM_COMPONENT');
    expect(error.meta?.file, show(fetched)).toBe(network.codePath);
    expect(error.meta?.problem, show(fetched)).toBe('WASM_IMPORT_NOT_ALLOWED');
    expect(error.detail ?? '', show(fetched)).toContain('wasi:sockets');
    expect(await versionsOf(request, admin, network.id)).toEqual([]);
  });

  test('a JavaScript hook has no fetch', async ({ request, moduleFixture }) => {
    test.setTimeout(180_000);
    const own = await scratchCollection(request, admin);
    let installed: Install | null = null;
    try {
      const bundle = serveStubModule(moduleFixture.space('wasm-js'), { collection: own.name, javascript: true });
      installed = await fetchAndInstall(request, admin, bundle);
      const allowed = await writeRecord(request, admin, own.name, { name: 'allow' });
      expect(allowed.status, show(allowed)).toBe(201);
      const net = await writeRecord(request, admin, own.name, { name: 'net' });
      const error = expectError(net, 422, 'MODULE_REJECTED');
      expect(error.detail).toBe('ReferenceError');
    } finally {
      await uninstall(request, admin, installed);
      await dropScratch(request, admin, own);
    }
  });

  test('an undeclared read is refused to the hook', async ({ request }) => {
    const { collection } = names();
    if (readable === null) throw new Error('the readable collection was not made');
    for (const name of ['first', 'second']) {
      const seeded = await writeRecord(request, admin, readable.name, { name });
      expect(seeded.status, show(seeded)).toBe(201);
    }
    // `code` names the collection the stub reads: its declared one, then its own (not in `reads`).
    const declared = await writeRecord(request, admin, collection, { name: 'read', code: readable.name });
    expect(expectError(declared, 422, 'MODULE_REJECTED').detail).toBe('found 2');
    const undeclared = await writeRecord(request, admin, collection, { name: 'read', code: collection });
    expect(expectError(undeclared, 422, 'MODULE_REJECTED').detail).toBe('not-declared');
  });

  test('a hook reads only its own tenant', async ({ request }) => {
    const other = need(tenantB, 'needs TENANT_B_BASE_URL and TENANT_B_TOKEN');
    const { collection } = names();
    if (readable === null) throw new Error('the readable collection was not made');
    // Tenant B gets a collection of the same name with records of its own.
    const twin = await scratchCollection(request, other, readable.name);
    try {
      for (const name of ['b-first', 'b-second', 'b-third']) {
        const seeded = await writeRecord(request, other, twin.name, { name });
        expect(seeded.status, show(seeded)).toBe(201);
      }
      const listed = await call(request, admin, 'GET', `/api/${readable.name}?page[size]=50`);
      expect(listed.status, show(listed)).toBe(200);
      const own = resourcesOf(listed).length;
      const read = await writeRecord(request, admin, collection, { name: 'read', code: readable.name });
      expect(expectError(read, 422, 'MODULE_REJECTED').detail).toBe(`found ${own}`);
    } finally {
      await dropScratch(request, other, twin);
    }
  });

  test("a hook's clock reads the write's time", async ({ request }) => {
    const { collection } = names();
    const written = await writeRecord(request, admin, collection, { name: 'clock' });
    expect(written.status, show(written)).toBe(201);
    const { note, createdAt } = resourceOf(written).attributes;
    expect(typeof note, show(written)).toBe('string');
    expect(typeof createdAt, show(written)).toBe('string');
    expect(Date.parse(note as string)).toBe(Date.parse(createdAt as string));
  });

  test("a disabled module's hook does not run", async ({ request }) => {
    const { collection } = names();
    if (install === null) throw new Error('the stub module was not installed');
    await setEnabled(request, admin, install, false);
    try {
      // No wait: a committed disable is in force on every replica for the next write (C12),
      // whatever the hook would have answered.
      const conflict = await writeRecord(request, admin, collection, { name: 'conflict' });
      expect(conflict.status, `${show(conflict)} ${JSON.stringify(errorsOf(conflict))}`).toBe(201);
      const change = await writeRecord(request, admin, collection, { name: 'change' });
      expect(change.status, `${show(change)} ${JSON.stringify(errorsOf(change))}`).toBe(201);
      expect(resourceOf(change).attributes.note ?? null, show(change)).toBeNull();
    } finally {
      await setEnabled(request, admin, install, true);
    }
    const again = await writeRecord(request, admin, collection, { name: 'reject' });
    expectError(again, 422, 'MODULE_REJECTED');
  });
});
