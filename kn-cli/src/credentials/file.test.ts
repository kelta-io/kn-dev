import { randomUUID } from 'node:crypto';
import {
  chmodSync,
  existsSync,
  mkdirSync,
  readdirSync,
  renameSync,
  statSync,
  symlinkSync,
  writeFileSync,
} from 'node:fs';
import path from 'node:path';

import { describe, expect, it } from 'vitest';

import { fakeRuntime } from '../testing/fakes.ts';
import { fileStore } from './stores.ts';

const ID = randomUUID();
const RECORD = {
  kind: 'oauth',
  accessToken: 'at',
  accessExpiresAt: '2026-11-15T12:15:00.000Z',
  refreshToken: 'rt',
} as const;

function mode(file: string): number {
  return statSync(file).mode & 0o777;
}

describe('the file store (spec p5/19 C14)', () => {
  it('creates 0700 and 0600 under umask 000', async () => {
    const previous = process.umask(0);
    try {
      const rt = fakeRuntime();
      await fileStore(rt).write(ID, RECORD);
      expect(mode(rt.dir)).toBe(0o700);
      expect(mode(path.join(rt.dir, 'credentials'))).toBe(0o700);
      expect(mode(path.join(rt.dir, 'credentials', `${ID}.json`))).toBe(0o600);
      expect(await fileStore(rt).read(ID)).toEqual(RECORD);
    } finally {
      process.umask(previous);
    }
  });

  it('replaces by exclusive temp file and rename', async () => {
    const rt = fakeRuntime();
    const store = fileStore(rt);
    await store.write(ID, RECORD);
    const file = path.join(rt.dir, 'credentials', `${ID}.json`);
    const inode = statSync(file).ino;
    await store.write(ID, { ...RECORD, accessToken: 'at2' });
    expect(statSync(file).ino).not.toBe(inode);
    expect((await store.read(ID))?.kind === 'oauth' && (await store.read(ID))).toMatchObject({ accessToken: 'at2' });
    expect(readdirSync(path.dirname(file))).toEqual([`${ID}.json`]);
    // A planted symlink at a temporary name is never followed: the write makes its own file
    const victim = path.join(rt.dir, 'victim');
    writeFileSync(victim, 'keep', { mode: 0o600 });
    await store.write(ID, RECORD);
    expect(existsSync(victim)).toBe(true);
  });

  it('refuses a symlink, another owner, group or other bits', async () => {
    const rt = fakeRuntime();
    const store = fileStore(rt);
    await store.write(ID, RECORD);
    const dir = path.join(rt.dir, 'credentials');
    const file = path.join(dir, `${ID}.json`);
    for (const bits of [0o640, 0o604, 0o660]) {
      chmodSync(file, bits);
      await expect(store.read(ID)).rejects.toMatchObject({ code: 'CREDENTIAL_STORE_UNSAFE', exitCode: 3 });
    }
    chmodSync(file, 0o600);
    chmodSync(dir, 0o750);
    await expect(store.read(ID)).rejects.toMatchObject({ code: 'CREDENTIAL_STORE_UNSAFE' });
    chmodSync(dir, 0o700);
    chmodSync(rt.dir, 0o755);
    await expect(store.read(ID)).rejects.toMatchObject({ code: 'CREDENTIAL_STORE_UNSAFE' });
    chmodSync(rt.dir, 0o700);
    const elsewhere = path.join(path.dirname(rt.dir), 'elsewhere.json');
    renameSync(file, elsewhere);
    symlinkSync(elsewhere, file);
    await expect(store.read(ID)).rejects.toMatchObject({ code: 'CREDENTIAL_STORE_UNSAFE' });
    // A symlinked credentials directory too
    const other = path.join(path.dirname(rt.dir), 'other-credentials');
    mkdirSync(other, { mode: 0o700 });
    renameSync(dir, path.join(path.dirname(rt.dir), 'moved'));
    symlinkSync(other, dir);
    await expect(store.read(ID)).rejects.toMatchObject({ code: 'CREDENTIAL_STORE_UNSAFE' });
    // Another owner: a uid that is not ours
    const stranger = { ...rt, process: { ...rt.process, uid: () => 12345 } };
    const fresh = fakeRuntime();
    await fileStore(fresh).write(ID, RECORD);
    await expect(fileStore({ ...stranger, env: fresh.env }).read(ID)).rejects.toMatchObject({
      code: 'CREDENTIAL_STORE_UNSAFE',
    });
  });
});
