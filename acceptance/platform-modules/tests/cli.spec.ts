/**
 * P5.19 — kn-cli foundation (spec kn-dev/specs/p5/19-kn-cli-foundation.md §6): the binaries the
 * platform serves, the browser sign-in, profiles, the token store, `kelta api` and self-update.
 * Kelta Next only. Every case needs slice p5/19 and skips until it is built.
 *
 * The CLI cases run the binary the stack serves for this runner (support/cli.ts `cliBinary`), each
 * in its own config directory with the file store. Environment: support/cli.ts.
 */
import { createServer } from 'node:http';
import type { AddressInfo } from 'node:net';
import { chmodSync, copyFileSync, existsSync, lstatSync, mkdtempSync, readFileSync, renameSync, symlinkSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { spawnSync } from 'node:child_process';

import { expect, test } from '@playwright/test';

import {
  callbackOf,
  cliBinary,
  cliUrl,
  configDir,
  credentialsDir,
  eventually,
  recordFiles,
  restore,
  snapshot,
  downloadTarget,
  env,
  fetchManifest,
  firstError,
  login,
  meStatus,
  mintPat,
  modeOf,
  registerStoredSecrets,
  run,
  runnerTarget,
  sha256,
  signInOnIssuerPage,
  start,
  startLogin,
  storedSecrets,
  authorizeUrlOf,
} from '../support/cli';
import { forSlice } from '../support/slices';

const TARGETS = ['darwin-arm64', 'linux-arm64', 'linux-x64'];
const SKEW_ALWAYS = { KN_CLI_REFRESH_SKEW_SECONDS: '3600' };

/** Stdout of a successful run, parsed. */
function json<T>(result: { status: number | null; stdout: string; stderr: string }): T {
  expect(result.status, result.stderr).toBe(0);
  return JSON.parse(result.stdout) as T;
}

test.describe('P5.19 kn-cli: the served binaries', forSlice('p5/19'), () => {
  test('the manifest names the served build, its three targets and their digests', async () => {
    const manifest = await fetchManifest();
    expect(manifest.manifestVersion).toBe(1);
    expect(manifest.version).toMatch(/^\d+\.\d+\.\d+$/);
    expect(manifest.commit).toMatch(/^[0-9a-f]{40}$/);
    expect(Number.isNaN(Date.parse(manifest.builtAt))).toBe(false);
    expect(Object.keys(manifest.targets).sort()).toEqual(TARGETS);
    for (const [target, entry] of Object.entries(manifest.targets)) {
      expect(entry.path, target).toBe(`/cli/releases/${manifest.version}/kelta-${target}`);
      expect(entry.sha256, target).toMatch(/^[0-9a-f]{64}$/);
      expect(entry.size, target).toBeGreaterThan(0);
    }
  });

  test("the manifest's digests equal the distribution's pin", async () => {
    const pinned = env.pinnedFiles;
    test.skip(pinned === null, 'KN_CLI_PINNED_FILES is not set (the gate sets it)');
    const manifest = await fetchManifest();
    for (const target of TARGETS) {
      expect(manifest.targets[target]?.sha256, target).toBe(pinned?.[target]?.sha256);
      expect(manifest.targets[target]?.size, target).toBe(pinned?.[target]?.size);
    }
  });

  test("each target downloads with the manifest's size and SHA-256", async () => {
    const manifest = await fetchManifest();
    const sums = await fetch(cliUrl('SHA256SUMS'));
    expect(sums.status).toBe(200);
    const lines = (await sums.text()).trim().split('\n');
    for (const target of TARGETS) {
      const bytes = await downloadTarget(manifest, target);
      expect(lines, target).toContain(`${sha256(bytes)}  kelta-${target}`);
      const head = await fetch(`${env.origin}${manifest.targets[target]?.path}`, { method: 'HEAD' });
      expect(head.status, `HEAD ${target}`).toBe(200);
      expect(head.headers.get('content-type'), target).toBe('application/octet-stream');
    }
  });

  test('the manifest and config are not cached, and release files are immutable', async () => {
    const manifest = await fetchManifest();
    for (const file of ['manifest.json', 'config.json']) {
      const answer = await fetch(cliUrl(file));
      expect(answer.status, file).toBe(200);
      expect(answer.headers.get('cache-control'), file).toContain('no-cache');
    }
    const release = await fetch(`${env.origin}${manifest.targets['linux-x64']?.path}`, { method: 'HEAD' });
    expect(release.headers.get('cache-control')).toContain('immutable');
    expect(release.headers.get('content-encoding')).toBeNull();
  });

  test("config.json names the stack's issuer base and the CLI client", async () => {
    const answer = await fetch(cliUrl('config.json'));
    expect(answer.status).toBe(200);
    const config = (await answer.json()) as { issuerBase: string; clientId: string; version: string };
    expect(config.issuerBase).toBe(env.issuerBase);
    expect(config.clientId).toBe('kelta-cli');
    expect(config.version).toBe((await fetchManifest()).version);
  });

  test('/cli/** answers only GET and HEAD, and no other path', async () => {
    for (const method of ['POST', 'PUT', 'DELETE']) {
      const answer = await fetch(cliUrl('manifest.json'), { method, body: method === 'DELETE' ? undefined : '{}' });
      expect([404, 405], method).toContain(answer.status);
    }
    const missing = await fetch(cliUrl('no-such-file'));
    expect(missing.status).toBe(404);
    const listing = await fetch(cliUrl('releases/'));
    expect([403, 404]).toContain(listing.status);
  });

  test('install.sh installs the served binary after checking its digest', async () => {
    const target = runnerTarget();
    test.skip(target === null || !target.startsWith('linux'), 'install.sh is checked on a Linux runner');
    const script = await fetch(cliUrl('install.sh'));
    expect(script.status).toBe(200);
    const into = mkdtempSync(path.join(tmpdir(), 'kn-cli-install-'));
    const installed = spawnSync('sh', ['-s', '--', '--origin', env.origin], {
      input: await script.text(),
      encoding: 'utf-8',
      env: { PATH: process.env.PATH ?? '', HOME: into, KN_INSTALL_DIR: path.join(into, 'bin') },
      timeout: 120_000,
    });
    expect(installed.status, installed.stderr).toBe(0);
    const file = path.join(into, 'bin', 'kelta');
    expect(modeOf(file)).toBe(0o755);
    const manifest = await fetchManifest();
    expect(sha256(readFileSync(file))).toBe(manifest.targets[target as string]?.sha256);
  });

  test("version prints the served build's version, commit and target", async () => {
    const manifest = await fetchManifest();
    const version = json<{ version: string; commit: string; target: string }>(await run(['version', '--output', 'json'], { dir: configDir() }));
    expect(version).toEqual({ version: manifest.version, commit: manifest.commit, target: runnerTarget() });
    const short = await run(['--version'], { dir: configDir() });
    expect(short.status).toBe(0);
    expect(short.stdout.trim()).toBe(manifest.version);
  });
});

test.describe('P5.19 kn-cli: sign-in and the token store', forSlice('p5/19'), () => {
  test('auth login signs in through the browser and api reaches the tenant as the user', async ({ page }) => {
    const dir = configDir();
    const { cli, authorize } = await startLogin(dir);
    // PKCE S256, scope openid, the CLI client, a loopback callback on the tenant's path
    expect(authorize.searchParams.get('client_id')).toBe('kelta-cli');
    expect(authorize.searchParams.get('code_challenge_method')).toBe('S256');
    expect(authorize.searchParams.get('code_challenge')).toMatch(/^[A-Za-z0-9_-]{43}$/);
    expect(authorize.searchParams.get('scope')).toBe('openid');
    expect(authorize.toString().startsWith(`${env.issuer}/`)).toBe(true);
    const { redirect } = callbackOf(authorize);
    expect(redirect.hostname).toBe('127.0.0.1');
    expect(redirect.pathname).toBe(`/${env.slug}/auth/callback`);
    await signInOnIssuerPage(page, authorize);
    const signedIn = await cli.done;
    expect(signedIn.status, signedIn.stderr).toBe(0);
    registerStoredSecrets(dir);
    const me = json<{ data: { type: string; attributes: Record<string, unknown> } }>(await run(['api', 'GET', '/api/me'], { dir }));
    expect(JSON.stringify(me.data.attributes).toLowerCase()).toContain(env.username.toLowerCase());
  });

  test('the file store is 0600 in a 0700 directory under umask 000, and no output or config holds a token', async ({ browser }) => {
    const dir = configDir();
    // the CLI creates the config directory itself, under a umask that would grant everything
    const signedIn = await login(browser, dir, [], { openUmask: true });
    expect(modeOf(dir)).toBe(0o700);
    expect(modeOf(credentialsDir(dir))).toBe(0o700);
    expect(recordFiles(dir).length).toBe(1);
    for (const file of recordFiles(dir)) expect(modeOf(file)).toBe(0o600);
    expect(modeOf(path.join(dir, 'config.json'))).toBe(0o600);
    const secrets = storedSecrets(dir);
    expect(secrets.length, 'the store holds the session').toBeGreaterThan(0);
    const status = await run(['auth', 'status', '--output', 'json'], { dir });
    const me = await run(['api', 'GET', '/api/me', '--verbose'], { dir });
    const config = readFileSync(path.join(dir, 'config.json'), 'utf-8');
    for (const secret of secrets) {
      for (const [name, text] of [
        ['login stdout', signedIn.stdout],
        ['login stderr', signedIn.stderr],
        ['status', status.stdout + status.stderr],
        ['api --verbose stderr', me.stderr],
        ['config.json', config],
      ] as const) {
        expect(text.includes(secret), `${name} holds a stored token`).toBe(false);
      }
    }
    expect(me.stderr).toContain('[redacted]');
  });

  test('auto uses the file and says so when no keychain answers', async ({ browser }) => {
    test.skip(process.platform !== 'linux', 'a Linux runner without a session bus has no keychain');
    const dir = configDir();
    const signedIn = await login(browser, dir, [], { env: { KN_CREDENTIAL_STORE: undefined } });
    expect(signedIn.stderr.toLowerCase()).toContain('file');
    const status = json<{ store: string }>(await run(['auth', 'status', '--output', 'json', '--offline'], { dir, env: { KN_CREDENTIAL_STORE: undefined } }));
    expect(status.store).toBe('file');
    for (const file of recordFiles(dir)) expect(modeOf(file)).toBe(0o600);
  });

  test('a wrong state, another path or a POST on the callback port is refused and the sign-in waits', async ({ page }) => {
    const dir = configDir();
    const { cli, authorize } = await startLogin(dir);
    const { redirect, state } = callbackOf(authorize);
    const wrongState = new URL(redirect);
    wrongState.search = new URLSearchParams({ code: 'guessed', state: `${state}x` }).toString();
    expect((await fetch(wrongState)).status).toBe(400);
    const otherPath = new URL(redirect);
    otherPath.pathname = '/other';
    otherPath.search = new URLSearchParams({ code: 'guessed', state }).toString();
    expect((await fetch(otherPath)).status).toBe(400);
    const posted = new URL(redirect);
    posted.search = new URLSearchParams({ code: 'guessed', state }).toString();
    expect((await fetch(posted, { method: 'POST' })).status).toBe(400);
    // still waiting: the real sign-in completes
    await signInOnIssuerPage(page, authorize);
    const signedIn = await cli.done;
    expect(signedIn.status, signedIn.stderr).toBe(0);
    registerStoredSecrets(dir);
  });

  test("an error callback with the sign-in's state fails the sign-in with exit 3 and stores nothing", async () => {
    const dir = configDir();
    const { cli, authorize } = await startLogin(dir, ['--output', 'json']);
    const { redirect, state } = callbackOf(authorize);
    const denied = new URL(redirect);
    denied.search = new URLSearchParams({ error: 'access_denied', state }).toString();
    const page = await fetch(denied);
    expect(page.headers.get('cache-control')).toContain('no-store');
    expect(page.headers.get('referrer-policy')).toBe('no-referrer');
    const result = await cli.done;
    expect(result.status).toBe(3);
    expect(firstError(result).code).toBe('AUTHORIZATION_DENIED');
    expect(storedSecrets(dir)).toEqual([]);
  });

  test('no callback before --timeout fails LOGIN_TIMEOUT and closes the port', async () => {
    const dir = configDir();
    const { cli, authorize } = await startLogin(dir, ['--timeout', '10', '--output', 'json']);
    const { redirect } = callbackOf(authorize);
    const result = await cli.done;
    expect(result.status).toBe(3);
    expect(firstError(result).code).toBe('LOGIN_TIMEOUT');
    await expect(fetch(redirect)).rejects.toThrow();
  });

  test('a discovery issuer that differs from the configured one is refused', async () => {
    // A local issuer whose discovery names another issuer (spec C2)
    const server = createServer((request, response) => {
      const { port } = server.address() as AddressInfo;
      const self = `http://127.0.0.1:${port}`;
      if (request.url?.endsWith('/.well-known/openid-configuration')) {
        response.writeHead(200, { 'Content-Type': 'application/json' }).end(
          JSON.stringify({ issuer: `${self}/someone-else`, authorization_endpoint: `${self}/a`, token_endpoint: `${self}/t` }),
        );
      } else {
        response.writeHead(404).end();
      }
    });
    await new Promise<void>((resolve) => server.listen(0, '127.0.0.1', resolve));
    try {
      const { port } = server.address() as AddressInfo;
      const result = await run(
        ['auth', 'login', '--base-url', env.baseUrl, '--issuer', `http://127.0.0.1:${port}/${env.slug}`, '--no-browser', '--output', 'json'],
        { dir: configDir() },
      );
      expect(result.status).toBe(3);
      expect(firstError(result).code).toBe('ISSUER_MISMATCH');
      expect(authorizeUrlOf(result.stderr)).toBeNull();
    } finally {
      server.close();
    }
  });

  test('a due access token is refreshed, and parallel due commands never trip reuse detection', async ({ browser }) => {
    const dir = configDir();
    await login(browser, dir);
    const before = storedSecrets(dir);
    const refreshed = await run(['api', 'GET', '/api/me'], { dir, env: SKEW_ALWAYS });
    expect(refreshed.status, refreshed.stderr).toBe(0);
    const after = registerStoredSecrets(dir);
    expect(after, 'the refresh rotated the stored tokens').not.toEqual(before);
    // Four at once, each due: the lock serializes them, and a command that finds the record changed
    // after taking the lock uses it (C16), so no rotated token is presented twice
    const runs = await Promise.all([1, 2, 3, 4].map(async () => (await start(['api', 'GET', '/api/me'], { dir, env: SKEW_ALWAYS })).done));
    for (const result of runs) expect(result.status, result.stderr).toBe(0);
    registerStoredSecrets(dir);
    const still = await run(['api', 'GET', '/api/me'], { dir, env: SKEW_ALWAYS });
    expect(still.status, still.stderr).toBe(0);
    registerStoredSecrets(dir);
  });

  test('a stolen copy of the store is detected: reuse revokes the session for both copies', async ({ browser }) => {
    const dir = configDir();
    await login(browser, dir);
    const stolen = snapshot(dir);
    expect((await run(['api', 'GET', '/api/me'], { dir, env: SKEW_ALWAYS })).status).toBe(0);
    registerStoredSecrets(dir);
    const current = snapshot(dir);
    // The thief presents the rotated refresh token: reuse
    restore(dir, stolen);
    const thief = await run(['api', 'GET', '/api/me', '--output', 'json'], { dir, env: SKEW_ALWAYS });
    expect(thief.status).toBe(3);
    expect(firstError(thief).code).toBe('SESSION_ENDED');
    // The person's copy is revoked with the family
    restore(dir, current);
    const owner = await run(['api', 'GET', '/api/me', '--output', 'json'], { dir, env: SKEW_ALWAYS });
    expect(owner.status).toBe(3);
    expect(firstError(owner).code).toBe('SESSION_ENDED');
  });

  test('logout revokes the session on the server before deleting it', async ({ browser }) => {
    const dir = configDir();
    await login(browser, dir);
    const copy = snapshot(dir);
    const out = await run(['auth', 'logout'], { dir });
    expect(out.status, out.stderr).toBe(0);
    expect(storedSecrets(dir)).toEqual([]);
    // A copy taken before the sign-out cannot refresh
    restore(dir, copy);
    expect((await run(['api', 'GET', '/api/me'], { dir, env: SKEW_ALWAYS })).status).toBe(3);
    // and its access token is refused once the revocation reaches the edge
    await eventually('the revoked access token is refused', async () => {
      restore(dir, copy);
      return (await run(['api', 'GET', '/api/me'], { dir })).status === 3;
    });
  });

  test('auth status shows the profile, issuer, method and store, never a token', async ({ browser }) => {
    const dir = configDir();
    await login(browser, dir);
    const status = json<Record<string, unknown>>(await run(['auth', 'status', '--output', 'json'], { dir }));
    expect(status).toMatchObject({
      profile: env.slug,
      baseUrl: env.baseUrl,
      issuer: env.issuer,
      clientId: 'kelta-cli',
      method: 'oauth',
      store: 'file',
      authenticated: true,
    });
    expect(String(status.email).toLowerCase()).toBe(env.username.toLowerCase());
    const text = JSON.stringify(status);
    for (const secret of storedSecrets(dir)) expect(text.includes(secret)).toBe(false);
    for (const secret of storedSecrets(dir)) expect(text.includes(secret.slice(0, 8))).toBe(false);
  });
});

test.describe('P5.19 kn-cli: profiles', forSlice('p5/19'), () => {
  test('profiles: list marks the default, use switches, rename keeps the session, remove revokes it', async ({ browser }) => {
    const dir = configDir();
    await login(browser, dir);
    await login(browser, dir, ['--profile', 'second']);
    const listed = json<Array<{ name: string; active: boolean }>>(await run(['profile', 'list', '--output', 'json'], { dir }));
    expect(listed.map((row) => row.name).sort()).toEqual([env.slug, 'second'].sort());
    expect(listed.find((row) => row.active)?.name, 'the first profile is the default').toBe(env.slug);
    expect((await run(['profile', 'use', 'second'], { dir })).status).toBe(0);
    expect(json<{ profile: string }>(await run(['auth', 'status', '--output', 'json', '--offline'], { dir })).profile).toBe('second');
    expect((await run(['profile', 'rename', 'second', 'renamed'], { dir })).status).toBe(0);
    const renamed = await run(['api', 'GET', '/api/me', '--profile', 'renamed'], { dir });
    expect(renamed.status, renamed.stderr).toBe(0);
    const store = snapshot(dir);
    const config = path.join(mkdtempSync(path.join(tmpdir(), 'kn-cli-config-')), 'config.json');
    copyFileSync(path.join(dir, 'config.json'), config);
    expect((await run(['profile', 'remove', 'renamed'], { dir })).status).toBe(0);
    const left = json<Array<{ name: string }>>(await run(['profile', 'list', '--output', 'json'], { dir }));
    expect(left.map((row) => row.name)).toEqual([env.slug]);
    // remove signed the profile out: with both files put back, its session is gone on the server
    restore(dir, store);
    copyFileSync(config, path.join(dir, 'config.json'));
    const revoked = await run(['api', 'GET', '/api/me', '--profile', 'renamed'], { dir, env: SKEW_ALWAYS });
    expect(revoked.status).toBe(3);
    const kept = await run(['api', 'GET', '/api/me', '--profile', env.slug], { dir });
    expect(kept.status, kept.stderr).toBe(0);
  });

  test('profile show and remove of a missing profile exit 4; rename onto an existing one exits 5', async ({ browser }) => {
    const dir = configDir();
    await login(browser, dir);
    await login(browser, dir, ['--profile', 'other']);
    const show = await run(['profile', 'show', 'no-such-profile', '--output', 'json'], { dir });
    expect(show.status).toBe(4);
    expect(firstError(show).code).toBe('PROFILE_NOT_FOUND');
    expect((await run(['profile', 'remove', 'no-such-profile'], { dir })).status).toBe(4);
    const clash = await run(['profile', 'rename', 'other', env.slug, '--output', 'json'], { dir });
    expect(clash.status).toBe(5);
    expect(firstError(clash).code).toBe('PROFILE_EXISTS');
  });

  test('a login for another tenant without --profile changes nothing and exits 2', async ({ browser }) => {
    const dir = configDir();
    await login(browser, dir);
    const before = readFileSync(path.join(dir, 'config.json'), 'utf-8');
    const stored = recordFiles(dir).map((file) => readFileSync(file, 'utf-8'));
    const other = `${env.origin}/${env.slug}-other`;
    const result = await run(['auth', 'login', '--base-url', other, '--no-browser', '--output', 'json'], { dir });
    expect(result.status).toBe(2);
    expect(firstError(result).code).toBe('PROFILE_TENANT_MISMATCH');
    expect(authorizeUrlOf(result.stderr), 'refused before any sign-in').toBeNull();
    expect(readFileSync(path.join(dir, 'config.json'), 'utf-8')).toBe(before);
    expect(recordFiles(dir).map((file) => readFileSync(file, 'utf-8'))).toEqual(stored);
  });

  test('with-token stores a PAT from stdin, and logout --revoke revokes it', async ({ browser }) => {
    const session = configDir();
    await login(browser, session);
    const pat = await mintPat(session);
    const dir = configDir();
    const stored = await run(['auth', 'login', '--base-url', env.baseUrl, '--with-token'], { dir, stdin: `${pat.token}\n` });
    expect(stored.status, stored.stderr).toBe(0);
    expect(stored.stdout + stored.stderr).not.toContain(pat.token);
    const status = json<{ method: string; authenticated: boolean }>(await run(['auth', 'status', '--output', 'json'], { dir }));
    expect(status).toMatchObject({ method: 'pat', authenticated: true });
    expect((await run(['api', 'GET', '/api/me'], { dir })).status).toBe(0);
    expect(await meStatus(pat.token)).toBe(200);
    const out = await run(['auth', 'logout', '--revoke'], { dir });
    expect(out.status, out.stderr).toBe(0);
    expect(storedSecrets(dir)).toEqual([]);
    await eventually('the revoked PAT is refused', async () => (await meStatus(pat.token)) === 401);
  });

  test('KN_BASE_URL with KN_API_TOKEN works with no profile and writes nothing', async ({ browser }) => {
    const session = configDir();
    await login(browser, session);
    const pat = await mintPat(session);
    const dir = configDir();
    const result = await run(['api', 'GET', '/api/me'], { dir, env: { KN_BASE_URL: env.baseUrl, KN_API_TOKEN: pat.token } });
    expect(result.status, result.stderr).toBe(0);
    expect(existsSync(credentialsDir(dir))).toBe(false);
    expect(existsSync(path.join(dir, 'config.json'))).toBe(false);
    const alone = await run(['api', 'GET', '/api/me', '--output', 'json'], { dir, env: { KN_BASE_URL: env.baseUrl } });
    expect(alone.status).toBe(3);
    expect(firstError(alone).code).toBe('AUTH_REQUIRED');
    expect((await run(['api', 'DELETE', `/api/me/tokens/${pat.id}`, '--yes'], { dir: session })).status).toBe(0);
  });
});

test.describe('P5.19 kn-cli: errors, the store checks and api', forSlice('p5/19'), () => {
  test('a command with no session fails AUTH_REQUIRED, exit 3, as a JSON:API error', async () => {
    const result = await run(['api', 'GET', '/api/me'], { dir: configDir() });
    expect(result.status).toBe(3);
    // stderr is not a terminal here, so the error is one JSON:API line (C20)
    const error = firstError(result);
    expect(error.code).toBe('AUTH_REQUIRED');
    expect(error.meta?.exitCode).toBe(3);
    expect(result.stdout).toBe('');
  });

  test('a store readable by others or a symlinked store is refused', async ({ browser }) => {
    const dir = configDir();
    await login(browser, dir);
    const [file] = recordFiles(dir);
    if (file === undefined) throw new Error('no record file');
    chmodSync(file, 0o644);
    const open = await run(['api', 'GET', '/api/me', '--output', 'json'], { dir });
    expect(open.status).toBe(3);
    expect(firstError(open).code).toBe('CREDENTIAL_STORE_UNSAFE');
    chmodSync(file, 0o600);
    const elsewhere = path.join(mkdtempSync(path.join(tmpdir(), 'kn-cli-link-')), path.basename(file));
    renameSync(file, elsewhere);
    symlinkSync(elsewhere, file);
    expect(lstatSync(file).isSymbolicLink()).toBe(true);
    const linked = await run(['api', 'GET', '/api/me', '--output', 'json'], { dir });
    expect(linked.status).toBe(3);
    expect(firstError(linked).code).toBe('CREDENTIAL_STORE_UNSAFE');
  });

  test('api answers verbatim and maps statuses to exit codes', async ({ browser }) => {
    const dir = configDir();
    await login(browser, dir);
    const me = await run(['api', 'GET', '/api/me'], { dir });
    expect(me.status, me.stderr).toBe(0);
    const document = JSON.parse(me.stdout) as { data?: unknown };
    expect(document.data).toBeDefined();
    const missing = await run(['api', 'GET', '/api/no-such-route-p5-19', '--output', 'json'], { dir });
    expect(missing.status).toBe(4);
    expect(firstError(missing).status).toBe('404');
    const invalid = await run(['api', 'POST', '/api/me/tokens', '--data', '{"data":{"type":"personal-access-tokens","attributes":{}}}', '--yes', '--output', 'json'], {
      dir,
    });
    expect(invalid.status).toBe(1);
    expect(firstError(invalid).status).toMatch(/^4\d\d$/);
  });

  test('api refuses a path outside /api/, a dot segment and a forbidden header', async ({ browser }) => {
    const dir = configDir();
    await login(browser, dir);
    for (const args of [
      ['GET', 'https://example.com/api/me'],
      ['GET', '//example.com/api/me'],
      ['GET', '/api/../api/me'],
      ['GET', '/api/%2e%2e/me'],
      ['GET', 'api/me'],
      ['GET', '/ws/realtime'],
      ['GET', '/app/home'],
      ['GET', '/api/me', '--header', 'Authorization: Bearer x'],
      ['GET', '/api/me', '--header', 'Cookie: a=b'],
      ['GET', '/api/me', '--header', 'Transfer-Encoding: chunked'],
      ['GET', '/api/me', '--header', 'X-A: b\r\nX-B: c'],
      ['TRACE', '/api/me'],
    ]) {
      const result = await run(['api', ...args, '--output', 'json'], { dir });
      expect(result.status, args.join(' ')).toBe(2);
      expect(firstError(result).code, args.join(' ')).toBe('INVALID_ARGUMENTS');
    }
  });

  test('a non-GET api call without --yes and no terminal is refused before any request', async ({ browser }) => {
    const dir = configDir();
    await login(browser, dir);
    const body = JSON.stringify({ data: { type: 'personal-access-tokens', attributes: { name: 'p5-19 refused', expiresAt: new Date(Date.now() + 86_400_000).toISOString() } } });
    const result = await run(['api', 'POST', '/api/me/tokens', '--data', body, '--output', 'json'], { dir });
    expect(result.status).toBe(2);
    expect(firstError(result).code).toBe('CONFIRMATION_REQUIRED');
    const tokens = JSON.parse((await run(['api', 'GET', '/api/me/tokens'], { dir })).stdout) as { data: Array<{ attributes: { name: string } }> };
    expect(tokens.data.map((row) => row.attributes.name)).not.toContain('p5-19 refused');
  });
});

test.describe('P5.19 kn-cli: update and base URLs', forSlice('p5/19'), () => {
  test('update with the served build installed changes nothing', async () => {
    const source = await cliBinary();
    const copy = path.join(mkdtempSync(path.join(tmpdir(), 'kn-cli-update-')), 'kelta');
    copyFileSync(source, copy);
    chmodSync(copy, 0o755);
    const before = sha256(readFileSync(copy));
    const check = json<{ current: string; served: string; updateAvailable: boolean; target: string }>(
      await run(['update', '--check', '--base-url', env.baseUrl, '--output', 'json'], { dir: configDir(), binary: copy }),
    );
    const manifest = await fetchManifest();
    expect(check).toEqual({ current: manifest.version, served: manifest.version, updateAvailable: false, target: runnerTarget() });
    // no profile names this origin, so the install needs --yes (C26)
    const update = await run(['update', '--base-url', env.baseUrl, '--yes'], { dir: configDir(), binary: copy });
    expect(update.status, update.stderr).toBe(0);
    expect(sha256(readFileSync(copy))).toBe(before);
    expect(existsSync(`${copy}.new`)).toBe(false);
  });

  test('update from an origin no profile names needs --yes', async () => {
    const copy = path.join(mkdtempSync(path.join(tmpdir(), 'kn-cli-update-')), 'kelta');
    copyFileSync(await cliBinary(), copy);
    chmodSync(copy, 0o755);
    const before = sha256(readFileSync(copy));
    const refused = await run(['update', '--base-url', env.baseUrl, '--output', 'json'], { dir: configDir(), binary: copy });
    expect(refused.status).toBe(2);
    expect(firstError(refused).code).toBe('CONFIRMATION_REQUIRED');
    expect(sha256(readFileSync(copy))).toBe(before);
  });

  test('an http base URL off a loopback host is refused', async () => {
    const dir = configDir();
    const result = await run(['auth', 'login', '--base-url', 'http://example.com/acme', '--no-browser', '--output', 'json'], { dir });
    expect(result.status).toBe(2);
    expect(firstError(result).code).toBe('INVALID_ARGUMENTS');
    expect(authorizeUrlOf(result.stderr)).toBeNull();
    const update = await run(['update', '--check', '--base-url', 'http://example.com/acme', '--output', 'json'], { dir });
    expect(update.status).toBe(2);
  });
});
