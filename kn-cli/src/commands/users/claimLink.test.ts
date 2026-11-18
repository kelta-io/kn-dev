import { mkdtempSync, readFileSync, statSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';

import { describe, expect, it } from 'vitest';

import { cli } from '../../testing/seed.ts';
import { world } from '../../testing/world.ts';

const ID = '0f9c2f50-0000-4000-8000-000000000001';

function outPath(): string {
  return path.join(mkdtempSync(path.join(tmpdir(), 'kn-cli-claim-')), 'link');
}

describe('users claim-link (kn-dev spec p5/21 C23)', () => {
  it('prints the link once on stdout', async () => {
    const { rt } = await world();
    expect(await cli(rt, ['users', 'claim-link', ID, '--yes'])).toBe(0);
    const link = rt.captured.out.trim();
    expect(link).toMatch(/^https:\/\/kelta\.example\/auth\/acme\/claim#cl_/);
    expect(rt.captured.out).toBe(`${link}\n`);
    expect(rt.captured.err).toBe('');
    expect(await cli(rt, ['users', 'claim-link', ID])).toBe(2);
  });

  it('--out creates a 0600 file exclusively and prints only the path', async () => {
    const { rt } = await world();
    const out = outPath();
    expect(await cli(rt, ['users', 'claim-link', ID, '--out', out, '--yes'])).toBe(0);
    expect(statSync(out).mode & 0o777).toBe(0o600);
    const link = readFileSync(out, 'utf-8').trim();
    expect(link).toMatch(/^https:\/\//);
    expect(rt.captured.out).toContain(out);
    expect(rt.captured.out).not.toContain(link);
  });

  it('an existing --out path is FILE_EXISTS', async () => {
    const { rt } = await world();
    const out = outPath();
    writeFileSync(out, 'keep me');
    expect(await cli(rt, ['users', 'claim-link', ID, '--out', out, '--yes', '--output', 'json'])).toBe(5);
    expect(rt.captured.err).toContain('FILE_EXISTS');
    expect(readFileSync(out, 'utf-8')).toBe('keep me');
  });

  it('the link is in no verbose line, log or error', async () => {
    const { rt } = await world();
    const out = outPath();
    expect(await cli(rt, ['users', 'claim-link', ID, '--out', out, '--yes', '--verbose'])).toBe(0);
    const link = readFileSync(out, 'utf-8').trim();
    expect(rt.captured.err).toContain('> POST https://kelta.example/auth/acme/claim-links');
    expect(rt.captured.err).toContain('Authorization: [redacted]');
    expect(rt.captured.err + rt.captured.out).not.toContain(link);
    expect(await cli(rt, ['users', 'claim-link', ID, '--out', out, '--yes', '--verbose'])).toBe(5);
    expect(rt.captured.err).not.toContain(link);
  });
});
