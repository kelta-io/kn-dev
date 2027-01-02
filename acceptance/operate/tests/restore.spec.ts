/**
 * P8.44a: a database is restored from a backup, as the runbook
 * kn-core/docs/runbooks/restore.md says (spec specs/p8/44-data-safety.md, R5 to R10).
 *
 * The backup is taken, a person is erased after it, and the backup comes back. Status: written with the
 * spec; `kn erasure export` and `kn restore finish` are not built, so the cases cannot pass yet.
 */
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { expect, test } from '@playwright/test';

import { Stack, commitOf, enabled } from '../support/stack';

const PEOPLE = 'operate-people';
const DUMP = '/tmp/operate.dump';

test.describe.serial('P8.44a restore', () => {
  test.skip(!enabled || process.env.KN_OPERATE_RESTORE !== '1', 'needs kn restore finish (slice 44a): set KN_OPERATE=1 and KN_OPERATE_RESTORE=1 (README.md)');

  let stack: Stack;
  let commit = '';
  let kept = '';
  let erased = '';
  let oldToken = '';
  let folder = '';

  const nameOf = async (id: string): Promise<unknown> => {
    const read = await stack.api('GET', `${PEOPLE}/${id}`);
    return read.status === 200 ? (read.body.data as { attributes: Record<string, unknown> }).attributes.fullName : `status ${read.status}`;
  };

  async function erase(id: string): Promise<void> {
    const made = await stack.create('erasure-requests', { subjectCollection: PEOPLE, subjectId: id, mode: 'anonymize', reasonKey: 'subject-request' });
    const read = async () => ((await stack.api('GET', `erasure-requests/${made.id}`)).body.data as { attributes: Record<string, unknown> }).attributes;
    await expect.poll(async () => (await read()).status, { timeout: 180_000 }).toBe('PLANNED');
    const { total } = (await read()).counts as { total: number };
    const confirmed = await stack.api('PATCH', `erasure-requests/${made.id}`, {
      data: { type: 'erasure-requests', id: made.id, attributes: { status: 'CONFIRMED', confirmCounts: total } },
    });
    expect(confirmed.status, JSON.stringify(confirmed.body)).toBe(200);
    await expect.poll(async () => (await read()).status, { timeout: 180_000 }).toBe('COMPLETED');
  }

  test.beforeAll(async () => {
    commit = commitOf('KN_OPERATE_TO');
    folder = mkdtempSync(join(tmpdir(), 'kn-operate-export-'));
    stack = await Stack.create('restore');
    stack.start(commit);
    await stack.signIn();
    await stack.collection(PEOPLE, [{ name: 'fullName', classification: 'pii' }]);
    await expect.poll(async () => (await stack.api('GET', PEOPLE)).status).toBe(200);
    kept = (await stack.create(PEOPLE, { fullName: 'Kept Person' })).id;
    erased = (await stack.create(PEOPLE, { fullName: 'Erased Person' })).id;
    stack.postgres(commit, ['pg_dump', '-U', 'postgres', '-Fc', '-f', DUMP, 'kelta_next']);
    await erase(erased);
    oldToken = stack.accessToken;
  });
  test.afterAll(() => {
    stack?.remove();
    if (folder !== '') rmSync(folder, { recursive: true, force: true });
  });

  test('finish refuses without an answer about newer erasures', () => {
    const ran = stack.kn(commit, ['restore', 'finish']);
    expect(ran.status, ran.output).toBe(2);
    expect(ran.output).toContain('--no-newer-erasures');
  });

  test('finish refuses while a pod is connected', () => {
    const ran = stack.kn(commit, ['restore', 'finish', '--no-newer-erasures']);
    expect(ran.status, ran.output).toBe(1);
  });

  test("the runbook's commands, in its order, bring a restored stack up", async () => {
    // The newest readable database: here, the one that is given up.
    const exported = stack.kn(commit, ['erasure', 'export', '--out', '/operate/erasures'], folder);
    expect(exported.status, exported.output).toBe(0);
    stack.stop(commit);
    stack.postgres(commit, ['dropdb', '-U', 'postgres', '--force', 'kelta_next']);
    stack.postgres(commit, ['pg_restore', '-U', 'postgres', '--create', '-d', 'postgres', DUMP]);
    stack.migrate(commit);

    const finished = stack.kn(commit, ['restore', 'finish', '--erasures', '/operate/erasures'], folder);
    expect(finished.status, finished.output).toBe(0);
    expect(finished.output).not.toContain('Erased Person');

    stack.serve(commit);
    await expect.poll(() => stack.readiness(), { timeout: 120_000 }).toBe(200);
  });

  test('after finish, an old session has ended and sign-in works', async () => {
    expect((await stack.api('GET', 'me', undefined, oldToken)).status).toBe(401);
    await stack.signIn();
    expect((await stack.api('GET', 'me')).status).toBe(200);
  });

  test('an erasure made after the backup is made again', async () => {
    expect(await nameOf(kept)).toBe('Kept Person');
    expect(await nameOf(erased)).toBeNull();
  });
});
