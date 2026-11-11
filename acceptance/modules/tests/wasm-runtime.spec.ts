/**
 * Spec p4/11: the wasm runtime. A module's `runtime: wasm` hook and validator run inside the
 * write, under fuel, a memory cap and a deadline, with only the host functions they declare.
 *
 * Every case needs slice p4/11 and, to fetch and install the stub module, slices p4/01, p4/02 and
 * p4/03 (spec p4/11 §1). The stub's behaviors key on the written record's `name` (spec p4/11 → The
 * conformance stub); support/wasm.ts serves, fetches and installs it.
 */
import type { APIRequestContext } from '@playwright/test';

import { admin, call, errorsOf, expectError, resourceOf, show } from '../support/api';
import { forSlice } from '../support/slices';
import { expect, test } from '../support/test';
import {
  blockerCodes,
  dropScratch,
  dropVersion,
  fetchAndInstall,
  fetchVersion,
  installsOf,
  planInstall,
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
    const timed = async <T>(run: () => Promise<T>): Promise<{ value: T; ms: number }> => {
      const started = Date.now();
      const value = await run();
      return { value, ms: Date.now() - started };
    };
    // Four looping writes at once (below the tenant's wasm and request shares), and beside them
    // a read and a write that the hook allows.
    const loops = Array.from({ length: 4 }, () => timed(() => writeRecord(request, admin, collection, { name: 'loop' })));
    const read = timed(() => call(request, admin, 'GET', `/api/${collection}?page[size]=1`));
    const allowed = timed(() => writeRecord(request, admin, collection, { name: 'allow' }));
    const [readDone, allowedDone, ...loopsDone] = await Promise.all([read, allowed, ...loops]);
    for (const { value, ms } of loopsDone) {
      const error = expectError(value, 422, 'MODULE_FAILED');
      expect(error.meta?.reason, show(value)).toBe('fuel');
      // Fuel, not the 5 s deadline cap, ends it.
      expect(ms, show(value)).toBeLessThan(5_000);
    }
    expect(readDone.value.status, show(readDone.value)).toBe(200);
    expect(allowedDone.value.status, show(allowedDone.value)).toBe(201);
    expect(readDone.ms).toBeLessThan(2_000);
    expect(allowedDone.ms).toBeLessThan(2_000);
    expect(await recordsNamed(request, admin, collection, 'loop')).toEqual([]);
  });

  test('a memory bomb is capped, and the next write passes', async ({ request }) => {
    const { collection } = names();
    const bomb = await writeRecord(request, admin, collection, { name: 'bomb' });
    const error = expectError(bomb, 422, 'MODULE_FAILED');
    expect(error.meta?.reason, show(bomb)).toBe('memory');
    const next = await writeRecord(request, admin, collection, { name: 'allow' });
    expect(next.status, show(next)).toBe(201);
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
    const fetched = await fetchVersion(request, admin, network.url);
    expect(fetched.status, show(fetched)).toBe(201);
    const versionId = resourceOf(fetched).id;
    try {
      const plan = await planInstall(request, admin, versionId);
      expect(blockerCodes(plan), show(plan)).toContain('WASM_IMPORT_NOT_ALLOWED');
      expect(show(plan)).toContain('wasi:sockets');
      expect(await installsOf(request, admin, network.id)).toEqual([]);
    } finally {
      await dropVersion(request, admin, versionId);
    }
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
      // No wait: a committed disable is in force on every replica for the next write (C12).
      const written = await writeRecord(request, admin, collection, { name: 'reject' });
      expect(written.status, `${show(written)} ${JSON.stringify(errorsOf(written))}`).toBe(201);
    } finally {
      await setEnabled(request, admin, install, true);
    }
    const again = await writeRecord(request, admin, collection, { name: 'reject' });
    expectError(again, 422, 'MODULE_REJECTED');
  });
});
