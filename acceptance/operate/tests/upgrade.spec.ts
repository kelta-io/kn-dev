/**
 * P8.44b: an upgrade and a rollback, as an operator does them (spec
 * specs/p8/44-data-safety.md, R12, R13, R15, R17).
 *
 * KN_OPERATE_FROM is the release that runs, KN_OPERATE_TO the one it is upgraded to. The two need
 * not differ in any special way, but a pair in which the newer one adds a system collection is the
 * one that shows the most. Status: run on 2027-01-01. With such a pair the case after the migrate
 * fails (the spec's finding E4); with one commit as both releases every case passes.
 */
import { expect, test } from '@playwright/test';

import { Stack, commitOf, enabled } from '../support/stack';

const THINGS = 'operate-things';

test.describe.serial('P8.44b upgrade', () => {
  test.skip(!enabled, 'starts a whole stack: set KN_OPERATE=1 (README.md)');

  let stack: Stack;
  let from = '';
  let to = '';
  let before = '';
  let after = '';

  const titleOf = async (id: string): Promise<unknown> => {
    const read = await stack.api('GET', `${THINGS}/${id}`);
    return read.status === 200 ? (read.body.data as { attributes: Record<string, unknown> }).attributes.title : `status ${read.status}`;
  };

  test.beforeAll(async () => {
    from = commitOf('KN_OPERATE_FROM');
    to = commitOf('KN_OPERATE_TO');
    stack = await Stack.create('upgrade');
    stack.start(from);
    await stack.signIn();
    await stack.collection(THINGS, [{ name: 'title' }]);
    await expect.poll(async () => (await stack.api('GET', THINGS)).status).toBe(200);
    before = (await stack.create(THINGS, { title: 'written before' })).id;
  });
  test.afterAll(() => {
    stack?.remove();
  });

  test('the old pod answers signed-in requests after the new migrate', async () => {
    stack.migrate(to);
    // The old pod reloads within seconds of the migrate: look for a while, not once.
    for (let look = 0; look < 10; look += 1) {
      expect(await stack.readiness()).toBe(200);
      expect((await stack.api('GET', 'me')).status).toBe(200);
      expect(await titleOf(before)).toBe('written before');
      await new Promise((done) => setTimeout(done, 1_000));
    }
  });

  test('an old pod that restarts becomes ready', async () => {
    stack.restart(from);
    await expect.poll(() => stack.readiness(), { timeout: 120_000 }).toBe(200);
    expect(await titleOf(before)).toBe('written before');
  });

  test('data written before is there after', async () => {
    stack.serve(to);
    await expect.poll(() => stack.readiness(), { timeout: 120_000 }).toBe(200);
    await stack.signIn();
    expect(await titleOf(before)).toBe('written before');
    after = (await stack.create(THINGS, { title: 'written by the new release' })).id;
  });

  test('a rollback serves, with what the new release wrote', async () => {
    stack.migrate(from);
    stack.serve(from);
    await expect.poll(() => stack.readiness(), { timeout: 120_000 }).toBe(200);
    await stack.signIn();
    expect(await titleOf(before)).toBe('written before');
    expect(await titleOf(after)).toBe('written by the new release');
  });
});
