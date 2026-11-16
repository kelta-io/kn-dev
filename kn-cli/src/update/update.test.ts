import { createHash } from 'node:crypto';
import { chmodSync, existsSync, mkdtempSync, readFileSync, statSync, symlinkSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';

import { describe, expect, it } from 'vitest';

import { BASE, DEV, FakePlatform, fakeRuntime, json, ORIGIN, RELEASE } from '../testing/fakes.ts';
import { browserLogin, cli } from '../testing/seed.ts';

const NEW_BYTES = Buffer.from('#!/bin/sh\necho new kelta\n');
const OLD_BYTES = Buffer.from('#!/bin/sh\necho old kelta\n');

function sha(bytes: Uint8Array): string {
  return createHash('sha256').update(bytes).digest('hex');
}

function manifest(version: string, overrides: Record<string, unknown> = {}) {
  return {
    manifestVersion: 1,
    version,
    commit: 'b'.repeat(40),
    builtAt: '2026-11-14T10:00:00Z',
    targets: {
      'linux-x64': {
        path: `/cli/releases/${version}/kelta-linux-x64`,
        sha256: sha(NEW_BYTES),
        size: NEW_BYTES.length,
        ...overrides,
      },
    },
  };
}

function served(doc: unknown, bytes: Uint8Array = NEW_BYTES) {
  return (request: Request) => {
    const url = new URL(request.url);
    if (url.pathname === '/cli/manifest.json') return json(doc);
    if (url.pathname.startsWith('/cli/releases/'))
      return new Response(new Uint8Array(bytes), { headers: { 'Content-Type': 'application/octet-stream' } });
    return new Response(null, { status: 404 });
  };
}

function installed(): string {
  const file = path.join(mkdtempSync(path.join(tmpdir(), 'kn-cli-bin-')), 'kelta');
  writeFileSync(file, OLD_BYTES, { mode: 0o755 });
  return file;
}

function runtimeWith(handler: (request: Request) => Response, file: string) {
  const rt = fakeRuntime({ handler });
  rt.process.execPath = file;
  return rt;
}

describe('kelta update (spec p5/19 R15, C26)', () => {
  it('replaces atomically after the digest', async () => {
    const file = installed();
    const rt = runtimeWith(served(manifest('1.5.0')), file);
    const inode = statSync(file).ino;
    expect(await cli(rt, ['update', '--base-url', BASE, '--yes'])).toBe(0);
    expect(readFileSync(file)).toEqual(NEW_BYTES);
    expect(statSync(file).mode & 0o777).toBe(0o755);
    expect(statSync(file).ino).not.toBe(inode);
    expect(existsSync(`${file}.new`)).toBe(false);
  });

  it('a mismatch leaves the binary', async () => {
    const file = installed();
    const rt = runtimeWith(served(manifest('1.5.0'), Buffer.from('tampered')), file);
    expect(await cli(rt, ['update', '--base-url', BASE, '--yes', '--output', 'json'])).toBe(1);
    expect(rt.captured.err).toContain('DIGEST_MISMATCH');
    expect(readFileSync(file)).toEqual(OLD_BYTES);
    expect(existsSync(`${file}.new`)).toBe(false);
  });

  it('a path outside /cli/releases/, with a dot segment or percent-encoding is refused', async () => {
    for (const bad of [
      '/cli/other/kelta',
      '/cli/releases/../x',
      '/cli/releases/1.5.0/%2e%2e',
      'https://evil.example/cli/releases/k',
      '//evil.example/cli/releases/k',
    ]) {
      const file = installed();
      const rt = runtimeWith(served(manifest('1.5.0', { path: bad })), file);
      expect(await cli(rt, ['update', '--base-url', BASE, '--yes', '--output', 'json']), bad).toBe(1);
      expect(rt.captured.err).toContain('INVALID_RESPONSE');
      expect(rt.requests.some((r) => r.url.includes('/releases/') || r.url.includes('evil'))).toBe(false);
    }
  });

  it('no redirect is followed', async () => {
    const file = installed();
    const rt = runtimeWith((request) => {
      if (new URL(request.url).pathname === '/cli/manifest.json') return json(manifest('1.5.0'));
      return new Response(null, { status: 302, headers: { Location: 'https://evil.example/kelta' } });
    }, file);
    expect(await cli(rt, ['update', '--base-url', BASE, '--yes', '--output', 'json'])).toBe(1);
    expect(rt.captured.err).toContain('REDIRECT_REFUSED');
    expect(rt.requests.every((r) => r.redirect === 'manual')).toBe(true);
    expect(readFileSync(file)).toEqual(OLD_BYTES);
  });

  it('.new is created exclusively without following a symlink', async () => {
    const file = installed();
    const victim = path.join(path.dirname(file), 'victim');
    writeFileSync(victim, 'keep');
    symlinkSync(victim, `${file}.new`);
    const rt = runtimeWith(served(manifest('1.5.0')), file);
    expect(await cli(rt, ['update', '--base-url', BASE, '--yes'])).toBe(0);
    expect(readFileSync(victim, 'utf-8')).toBe('keep');
    expect(readFileSync(file)).toEqual(NEW_BYTES);
  });

  it("a symlinked binary's target is replaced", async () => {
    const file = installed();
    const link = path.join(mkdtempSync(path.join(tmpdir(), 'kn-cli-link-')), 'kelta');
    symlinkSync(file, link);
    const rt = runtimeWith(served(manifest('1.5.0')), link);
    expect(await cli(rt, ['update', '--base-url', BASE, '--yes'])).toBe(0);
    expect(readFileSync(file)).toEqual(NEW_BYTES);
    expect(statSync(link).isFile()).toBe(true);
  });

  it('--base-url of no profile asks or needs --yes', async () => {
    const file = installed();
    const rt = runtimeWith(served(manifest('1.5.0')), file);
    expect(await cli(rt, ['update', '--base-url', BASE, '--output', 'json'])).toBe(2);
    expect(rt.captured.err).toContain('CONFIRMATION_REQUIRED');
    expect(rt.requests).toHaveLength(0);
    rt.tty.stdin = true;
    rt.tty.stderr = true;
    rt.confirmAnswer = true;
    expect(await cli(rt, ['update', '--base-url', BASE])).toBe(0);
    // A configured profile's origin needs no question
    const platform = new FakePlatform();
    const signed = fakeRuntime({ handler: platform.handler, env: { KN_CREDENTIAL_STORE: 'file' } });
    expect(await browserLogin(signed)).toBe(0);
    platform.extra = served(manifest('1.5.0')) as never;
    const other = installed();
    signed.process.execPath = other;
    expect(await cli(signed, ['update'])).toBe(0);
    expect(readFileSync(other)).toEqual(NEW_BYTES);
  });

  it('no Authorization on downloads', async () => {
    const platform = new FakePlatform();
    const rt = fakeRuntime({ handler: platform.handler, env: { KN_CREDENTIAL_STORE: 'file' } });
    expect(await browserLogin(rt)).toBe(0);
    platform.extra = served(manifest('1.5.0')) as never;
    rt.process.execPath = installed();
    rt.requests.length = 0;
    expect(await cli(rt, ['update'])).toBe(0);
    expect(rt.requests.map((r) => r.url)).toEqual([
      `${ORIGIN}/cli/manifest.json`,
      `${ORIGIN}/cli/releases/1.5.0/kelta-linux-x64`,
    ]);
    for (const r of rt.requests) expect(r.headers.authorization).toBeUndefined();
  });

  it('older installs and says so', async () => {
    const file = installed();
    const rt = runtimeWith(served(manifest('1.3.9')), file);
    expect(await cli(rt, ['update', '--base-url', BASE, '--yes'])).toBe(0);
    expect(rt.captured.out).toContain('older');
    expect(readFileSync(file)).toEqual(NEW_BYTES);
    // the served build already installed: nothing to do
    const same = runtimeWith(served({ ...manifest(RELEASE.version), commit: RELEASE.commit }), installed());
    expect(await cli(same, ['update', '--check', '--base-url', BASE, '--output', 'json'])).toBe(0);
    expect(JSON.parse(same.captured.out)).toEqual({
      current: '1.4.0',
      served: '1.4.0',
      updateAvailable: false,
      target: 'linux-x64',
    });
  });

  it('not writable', async () => {
    const file = installed();
    chmodSync(path.dirname(file), 0o555);
    try {
      const rt = runtimeWith(served(manifest('1.5.0')), file);
      expect(await cli(rt, ['update', '--base-url', BASE, '--yes', '--output', 'json'])).toBe(
        process.getuid?.() === 0 ? 0 : 1,
      );
      if (process.getuid?.() !== 0) expect(rt.captured.err).toContain('UPDATE_NOT_WRITABLE');
    } finally {
      chmodSync(path.dirname(file), 0o755);
    }
  });

  it('dev build refuses', async () => {
    const file = installed();
    const rt = runtimeWith(served(manifest('1.5.0')), file);
    expect(await cli(rt, ['update', '--base-url', BASE, '--yes', '--output', 'json'], DEV)).toBe(2);
    expect(rt.captured.err).toContain('NOT_A_RELEASE_BINARY');
    expect(rt.requests).toHaveLength(0);
    // --check still reports
    expect(await cli(rt, ['update', '--check', '--base-url', BASE, '--output', 'json'], DEV)).toBe(0);
    // a target the release lacks
    const arm = runtimeWith(served(manifest('1.5.0')), installed());
    expect(
      await cli(arm, ['update', '--base-url', BASE, '--yes', '--output', 'json'], {
        ...RELEASE,
        target: 'linux-arm64',
      }),
    ).toBe(1);
    expect(arm.captured.err).toContain('TARGET_NOT_PUBLISHED');
  });
});
