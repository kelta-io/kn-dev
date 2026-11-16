/**
 * Test helpers that drive the program: a browser sign-in through the real loopback listener, and
 * reads of what the file store holds.
 */
import { readdirSync, readFileSync } from 'node:fs';
import path from 'node:path';

import type { BuildInfo } from '../build.ts';
import { runCli } from '../cli.ts';
import type { ExitCode } from '../errors.ts';
import { BASE, type FakeRuntime, RELEASE } from './fakes.ts';

export async function cli(rt: FakeRuntime, argv: string[], build: BuildInfo = RELEASE): Promise<ExitCode> {
  return runCli(argv, rt, build);
}

/** Waits until `read` returns a value. */
export async function until<T>(read: () => T | null, ms = 5000): Promise<T> {
  const ends = Date.now() + ms;
  for (;;) {
    const value = read();
    if (value !== null) return value;
    if (Date.now() > ends) throw new Error('timed out');
    await new Promise((resolve) => setTimeout(resolve, 10));
  }
}

export function authorizeUrlOf(text: string): URL | null {
  const match = /(https?:\/\/\S+\/authorize\?\S+)/.exec(text);
  return match === null ? null : new URL(match[1] as string);
}

/** `auth login --no-browser`, answered by a callback with a code: the sign-in's exit code. */
export async function browserLogin(rt: FakeRuntime, extra: string[] = []): Promise<ExitCode> {
  const running = cli(rt, ['auth', 'login', '--base-url', BASE, '--no-browser', ...extra]);
  const authorize = await until(() => authorizeUrlOf(rt.captured.err));
  const redirect = new URL(authorize.searchParams.get('redirect_uri') ?? '');
  redirect.search = new URLSearchParams({
    code: 'the-code',
    state: authorize.searchParams.get('state') ?? '',
  }).toString();
  rt.captured.err = rt.captured.err.replace(authorize.toString(), '[url]');
  await globalThis.fetch(redirect);
  return running;
}

export function recordFiles(rt: FakeRuntime): string[] {
  const dir = path.join(rt.dir, 'credentials');
  try {
    return readdirSync(dir)
      .filter((name) => name.endsWith('.json'))
      .map((name) => path.join(dir, name));
  } catch {
    return [];
  }
}

export function storedRecord(rt: FakeRuntime): Record<string, string> | null {
  const [file] = recordFiles(rt);
  return file === undefined ? null : (JSON.parse(readFileSync(file, 'utf-8')) as Record<string, string>);
}

export function configOf(rt: FakeRuntime): {
  defaultProfile: string | null;
  profiles: Record<string, { id: string; baseUrl: string; store: string; method: string; issuer: string | null }>;
} {
  return JSON.parse(readFileSync(path.join(rt.dir, 'config.json'), 'utf-8'));
}
