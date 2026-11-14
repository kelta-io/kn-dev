/**
 * Helpers for the kn-cli cases (spec p5/19). Not a test file.
 *
 * The cases test the build the stack serves: `cliBinary()` downloads this runner's target from the
 * stack's `/cli/` (its manifest names it) once per worker and checks its SHA-256, then each case
 * runs it in a config directory of its own. A browser sign-in drives the issuer's own page in
 * Playwright's Chromium, which follows the redirect to the CLI's loopback listener on this machine.
 *
 * Environment:
 *   API_BASE_URL        required. Tenant A's base URL, `<edge origin>/<slug>`.
 *   UI_USERNAME         required. Tenant A's admin (an ACTIVE INTERNAL user with a password),
 *   UI_PASSWORD         who signs in on the issuer's page. Not a platform admin.
 *   OIDC_ISSUER_BASE    required. The stack's KELTA_AUTH_ISSUER_URI; tenant A's issuer is
 *                       `<OIDC_ISSUER_BASE>/<slug>`.
 *   KN_CLI_PINNED_FILES optional. The distribution's pin of the CLI files as JSON,
 *                       `{"<target>": {"sha256": "…", "size": n}, …}`
 *                       (`python3 scripts/distribution.py get services.kn-cli.files`). The pin
 *                       case skips without it; the gate sets it.
 *   REVOCATION_BOUND_MS optional. How long a revocation may take to reach the edge (default 10000).
 *   KN_PHASE, KN_SLICES as support/slices.ts reads them.
 *
 * Nothing install-specific is written in a case: hosts, slugs and accounts come from the
 * environment (agent guide rule 0).
 */
import { spawn } from 'node:child_process';
import { createHash } from 'node:crypto';
import { chmodSync, cpSync, existsSync, mkdtempSync, readdirSync, readFileSync, rmSync, statSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';

import { expect, type Browser, type Page } from '@playwright/test';

import { registerSecret } from './run-secrets';

function optional(name: string): string | null {
  const value = process.env[name];
  return value === undefined || value.trim() === '' ? null : value.trim();
}

function required(name: string): string {
  const value = optional(name);
  if (value === null) throw new Error(`${name} is required for the CLI cases (see support/cli.ts)`);
  return value;
}

function trimBase(value: string): string {
  return value.replace(/\/+$/, '');
}

export const env = {
  /** `<origin>/<slug>` of tenant A. */
  get baseUrl(): string {
    return trimBase(required('API_BASE_URL'));
  },
  get origin(): string {
    return new URL(env.baseUrl).origin;
  },
  get slug(): string {
    const segments = new URL(env.baseUrl).pathname.split('/').filter((part) => part !== '');
    if (segments.length !== 1) throw new Error('API_BASE_URL must be <origin>/<slug>');
    return segments[0] as string;
  },
  get issuerBase(): string {
    return trimBase(required('OIDC_ISSUER_BASE'));
  },
  get issuer(): string {
    return `${env.issuerBase}/${env.slug}`;
  },
  get username(): string {
    return required('UI_USERNAME');
  },
  get password(): string {
    return registerSecret(required('UI_PASSWORD'));
  },
  get pinnedFiles(): Record<string, { sha256: string; size: number }> | null {
    const value = optional('KN_CLI_PINNED_FILES');
    return value === null ? null : (JSON.parse(value) as Record<string, { sha256: string; size: number }>);
  },
};

/** A URL under the stack's `/cli/`. */
export function cliUrl(file: string): string {
  return `${env.origin}/cli/${file.replace(/^\/+/, '')}`;
}

export interface ManifestTarget {
  path: string;
  sha256: string;
  size: number;
}

export interface Manifest {
  manifestVersion: number;
  version: string;
  commit: string;
  builtAt: string;
  targets: Record<string, ManifestTarget>;
}

export async function fetchManifest(): Promise<Manifest> {
  const answer = await fetch(cliUrl('manifest.json'));
  expect(answer.status, 'GET /cli/manifest.json').toBe(200);
  return (await answer.json()) as Manifest;
}

/** The target of this runner (spec p5/19 Terms), or null when the platform serves none for it. */
export function runnerTarget(): string | null {
  if (process.platform === 'linux' && process.arch === 'x64') return 'linux-x64';
  if (process.platform === 'linux' && process.arch === 'arm64') return 'linux-arm64';
  if (process.platform === 'darwin' && process.arch === 'arm64') return 'darwin-arm64';
  return null;
}

export function sha256(bytes: Uint8Array): string {
  return createHash('sha256').update(bytes).digest('hex');
}

/** Downloads `target`'s file as the manifest names it, and checks its size and digest. */
export async function downloadTarget(manifest: Manifest, target: string): Promise<Uint8Array> {
  const entry = manifest.targets[target];
  if (entry === undefined) throw new Error(`the manifest has no ${target}`);
  const answer = await fetch(`${env.origin}${entry.path}`);
  expect(answer.status, `GET ${entry.path}`).toBe(200);
  const bytes = new Uint8Array(await answer.arrayBuffer());
  expect(bytes.byteLength, `${target} size`).toBe(entry.size);
  expect(sha256(bytes), `${target} sha256`).toBe(entry.sha256);
  return bytes;
}

let binary: Promise<string> | null = null;

/** The served binary for this runner, downloaded once per worker into a private directory. */
export function cliBinary(): Promise<string> {
  binary ??= (async () => {
    const target = runnerTarget();
    if (target === null) throw new Error(`no CLI target for ${process.platform}-${process.arch}`);
    const bytes = await downloadTarget(await fetchManifest(), target);
    const dir = mkdtempSync(path.join(tmpdir(), 'kn-cli-bin-'));
    const file = path.join(dir, 'kelta');
    writeFileSync(file, bytes, { mode: 0o755 });
    chmodSync(file, 0o755);
    return file;
  })();
  return binary;
}

/** A config directory for one case, inside a private parent; it does not exist yet: the CLI creates it. */
export function configDir(): string {
  const parent = mkdtempSync(path.join(tmpdir(), 'kn-cli-case-'));
  return path.join(parent, 'config');
}

/** The directory of the file store's per-profile records (spec p5/19 C14). */
export function credentialsDir(dir: string): string {
  return path.join(dir, 'credentials');
}

/** The record files of the file store. */
export function recordFiles(dir: string): string[] {
  const records = credentialsDir(dir);
  return existsSync(records)
    ? readdirSync(records)
        .filter((name) => name.endsWith('.json'))
        .map((name) => path.join(records, name))
    : [];
}

/** A copy of the case's file store, to put back later: a "stolen" copy. */
export function snapshot(dir: string): string {
  const copy = path.join(mkdtempSync(path.join(tmpdir(), 'kn-cli-copy-')), 'credentials');
  cpSync(credentialsDir(dir), copy, { recursive: true });
  return copy;
}

/** Puts a copy back as the case's file store, with the store's modes. */
export function restore(dir: string, copy: string): void {
  const records = credentialsDir(dir);
  rmSync(records, { recursive: true, force: true });
  cpSync(copy, records, { recursive: true });
  chmodSync(records, 0o700);
  for (const file of recordFiles(dir)) chmodSync(file, 0o600);
}

export interface Run {
  status: number | null;
  stdout: string;
  stderr: string;
}

export interface RunOptions {
  dir: string;
  env?: Record<string, string | undefined>;
  stdin?: string;
  binary?: string;
  timeoutMs?: number;
  /** Run under `umask 000`, to show the store's modes do not depend on it. */
  openUmask?: boolean;
}

/** The environment every run gets: no inherited KN_* value, the case's config dir, the file store. */
function runEnv(options: RunOptions): Record<string, string> {
  const base: Record<string, string> = {};
  for (const [name, value] of Object.entries(process.env)) {
    if (value !== undefined && !name.startsWith('KN_') && name !== 'DBUS_SESSION_BUS_ADDRESS') base[name] = value;
  }
  const merged: Record<string, string | undefined> = {
    ...base,
    KN_CONFIG_DIR: options.dir,
    KN_CREDENTIAL_STORE: 'file',
    KN_UPDATE_CHECK: '0',
    ...options.env,
  };
  const out: Record<string, string> = {};
  for (const [name, value] of Object.entries(merged)) if (value !== undefined) out[name] = value;
  return out;
}

/** A running CLI process: its output so far, and its end. */
export interface Started {
  readonly stdout: () => string;
  readonly stderr: () => string;
  readonly done: Promise<Run>;
  kill(): void;
}

export async function start(args: string[], options: RunOptions): Promise<Started> {
  const file = options.binary ?? (await cliBinary());
  const child = options.openUmask
    ? spawn('sh', ['-c', 'umask 000 && exec "$0" "$@"', file, ...args], { env: runEnv(options), stdio: ['pipe', 'pipe', 'pipe'] })
    : spawn(file, args, { env: runEnv(options), stdio: ['pipe', 'pipe', 'pipe'] });
  let stdout = '';
  let stderr = '';
  child.stdout.on('data', (chunk: Buffer) => {
    stdout += chunk.toString('utf-8');
  });
  child.stderr.on('data', (chunk: Buffer) => {
    stderr += chunk.toString('utf-8');
  });
  if (options.stdin !== undefined) child.stdin.write(options.stdin);
  child.stdin.end();
  const timer = setTimeout(() => child.kill('SIGKILL'), options.timeoutMs ?? 120_000);
  const done = new Promise<Run>((resolve) => {
    child.on('close', (status) => {
      clearTimeout(timer);
      resolve({ status, stdout, stderr });
    });
  });
  return { stdout: () => stdout, stderr: () => stderr, done, kill: () => child.kill('SIGKILL') };
}

export async function run(args: string[], options: RunOptions): Promise<Run> {
  return (await start(args, options)).done;
}

/** The first JSON:API error object of a failed run's stderr (spec p5/19 C20). */
export function firstError(result: Run): { code?: string; status?: string; detail?: string; meta?: Record<string, unknown> } {
  const line = result.stderr
    .split('\n')
    .map((part) => part.trim())
    .filter((part) => part.startsWith('{'))
    .pop();
  if (line === undefined) throw new Error(`no JSON error on stderr: ${result.stderr.slice(0, 500)}`);
  const document = JSON.parse(line) as { errors?: Array<{ code?: string; status?: string; detail?: string; meta?: Record<string, unknown> }> };
  const first = document.errors?.[0];
  if (first === undefined) throw new Error(`no error object: ${line.slice(0, 500)}`);
  return first;
}

/** Polls `read` until it returns a value, or fails after `ms`. */
export async function waitFor<T>(what: string, read: () => T | null, ms = 30_000): Promise<T> {
  const ends = Date.now() + ms;
  for (;;) {
    const value = read();
    if (value !== null) return value;
    if (Date.now() > ends) throw new Error(`timed out waiting for ${what}`);
    await new Promise((resolve) => setTimeout(resolve, 100));
  }
}

/** The authorize URL a `--no-browser` sign-in printed on stderr. */
export function authorizeUrlOf(stderr: string): URL | null {
  const match = /(https?:\/\/\S+\/authorize\?\S+)/.exec(stderr);
  return match === null ? null : new URL(match[1] as string);
}

/** The loopback callback a sign-in's authorize URL names. */
export function callbackOf(authorize: URL): { redirect: URL; state: string } {
  const redirect = authorize.searchParams.get('redirect_uri');
  const state = authorize.searchParams.get('state');
  if (redirect === null || state === null) throw new Error('the authorize URL has no redirect_uri or state');
  return { redirect: new URL(redirect), state };
}

/** Signs tenant A's admin in on the issuer's page the sign-in URL opens. */
export async function signInOnIssuerPage(page: Page, authorize: URL): Promise<void> {
  await page.goto(authorize.toString());
  await page.locator('#username').waitFor({ state: 'visible', timeout: 45_000 });
  await page.locator('#username').fill(env.username);
  await page.locator('#password').fill(env.password);
  await page.locator('#submit').click();
}

/** Starts `auth login --no-browser` and waits until it prints the sign-in URL. */
export async function startLogin(dir: string, extra: string[] = [], options: Partial<RunOptions> = {}): Promise<{ cli: Started; authorize: URL }> {
  const cli = await start(['auth', 'login', '--base-url', env.baseUrl, '--no-browser', ...extra], { ...options, dir });
  const authorize = await waitFor('the sign-in URL', () => authorizeUrlOf(cli.stderr()));
  return { cli, authorize };
}

/**
 * A browser sign-in into `dir`'s profile (spec p5/19 C1): exits 0 and registers what it stored.
 * Each sign-in uses a new browser context, so the issuer has no session and shows its form.
 */
export async function login(browser: Browser, dir: string, extra: string[] = [], options: Partial<RunOptions> = {}): Promise<Run> {
  const context = await browser.newContext();
  try {
    const page = await context.newPage();
    const { cli, authorize } = await startLogin(dir, extra, options);
    await signInOnIssuerPage(page, authorize);
    const result = await cli.done;
    expect(result.status, result.stderr).toBe(0);
    registerStoredSecrets(dir);
    return result;
  } finally {
    await context.close();
  }
}

/** The secret fields of a secret record (spec p5/19 Terms). */
const SECRET_FIELDS = ['accessToken', 'refreshToken', 'token'];

/** The stored tokens of the file store: the secret fields of every record. */
export function storedSecrets(dir: string): string[] {
  const found: string[] = [];
  for (const file of recordFiles(dir)) {
    const record = JSON.parse(readFileSync(file, 'utf-8')) as Record<string, unknown>;
    for (const field of SECRET_FIELDS) {
      const value = record[field];
      if (typeof value === 'string' && value !== '') found.push(value);
    }
  }
  return found;
}

/** Registers every stored token with the run's secret inventory. */
export function registerStoredSecrets(dir: string): string[] {
  const secrets = storedSecrets(dir);
  for (const secret of secrets) registerSecret(secret);
  return secrets;
}

/** The file mode bits of `file`. */
export function modeOf(file: string): number {
  return statSync(file).mode & 0o777;
}

/** Every file name under `dir`. */
export function filesUnder(dir: string): string[] {
  return existsSync(dir) ? readdirSync(dir, { recursive: true }).map(String) : [];
}

/** Mints a PAT for the signed-in profile of `dir` through `kelta api` (a session may mint, spec p2/01 C2). */
export async function mintPat(dir: string): Promise<{ id: string; token: string }> {
  const expiresAt = new Date(Date.now() + 2 * 86_400_000).toISOString();
  const body = JSON.stringify({ data: { type: 'personal-access-tokens', attributes: { name: `p5-19 ${Date.now()}`, expiresAt } } });
  const result = await run(['api', 'POST', '/api/me/tokens', '--data', '-', '--yes'], { dir, stdin: body });
  expect(result.status, result.stderr).toBe(0);
  const document = JSON.parse(result.stdout) as { data: { id: string; attributes: { token: string } } };
  return { id: document.data.id, token: registerSecret(document.data.attributes.token) };
}

/** Polls `check` until it is true, or fails after REVOCATION_BOUND_MS. */
export async function eventually(what: string, check: () => Promise<boolean>): Promise<void> {
  const bound = Number(optional('REVOCATION_BOUND_MS') ?? '10000');
  const ends = Date.now() + bound;
  for (;;) {
    if (await check()) return;
    if (Date.now() > ends) throw new Error(`${what} within ${bound} ms`);
    await new Promise((resolve) => setTimeout(resolve, 250));
  }
}

/** A direct `GET /api/me` with `token`: its status. */
export async function meStatus(token: string): Promise<number> {
  const answer = await fetch(`${env.baseUrl}/api/me`, { headers: { Authorization: `Bearer ${token}`, Accept: 'application/vnd.api+json' } });
  return answer.status;
}
