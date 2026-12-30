/**
 * P5.22 — kn-cli agent ergonomics (spec kn-dev/specs/p5/22-cli-agent-ergonomics.md §6,
 * black-box): `manifest`, `docs`, `mcp serve`, `mcp install` and `sdk types`. Kelta Next only.
 * Every case needs slice p5/22 and skips until it is built.
 *
 * The cases run the binary the stack serves for this runner (support/cli.ts `cliBinary`), each in
 * its own config directory with the file store and its own HOME, so no case touches a real MCP
 * client's configuration. The MCP cases install kn-mcp on tenant A when fixtures.sh has not
 * (support/mcp.ts). A session case signs tenant A's admin in through the browser (`login`; the
 * profile is named after the slug, spec p5/19 C7); the others connect with KN_BASE_URL and
 * KN_API_TOKEN. Environment: support/api.ts and support/cli.ts.
 */
import { withCollectionPrefix } from '../../support/wire';
import { grantOwnedRecordAccess, releaseOwnedRecordAccess } from '../../support/owned-record-access';
import { chmodSync, existsSync, mkdirSync, mkdtempSync, readFileSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';

import { expect, test, type APIRequestContext } from '@playwright/test';

import { admin, call, resourceOf, show, tenantB, uniqueName, until } from '../support/api';
import { configDir, env, firstError, login, run, storedSecrets, type Run } from '../support/cli';
import { dropScratch, ensureInstalled, ensureLatest, mintPat, scratchCollection, type Scratch } from '../support/mcp';
import { registerSecret } from '../support/run-secrets';
import { forSlice, sliceBuilt } from '../support/slices';

const PROTOCOL = '2025-11-25';

/** A new empty HOME for one case. */
function home(): string {
  return mkdtempSync(path.join(tmpdir(), 'kn-p5-22-home-'));
}

/** KN_BASE_URL + KN_API_TOKEN for `token` on tenant A. */
function connection(token: string): Record<string, string> {
  return { KN_BASE_URL: env.baseUrl, KN_API_TOKEN: registerSecret(token) };
}

function json<T>(result: Run): T {
  expect(result.status, result.stderr).toBe(0);
  return JSON.parse(result.stdout) as T;
}

interface ManifestCommand {
  command: string;
  group: string | null;
  name: string;
  dangerous: boolean;
  requiresSession: boolean;
  passthrough: boolean;
  options: Array<{ flags: string; name: string; takesValue: boolean; repeat: boolean }>;
  examples: Array<{ command: string; description: string }>;
  verbs?: Array<{ command: string; examples: Array<{ command: string; description: string }> }>;
}

interface CommandManifest {
  manifestVersion: number;
  cli: { version: string; commit: string; target: string };
  exitCodes: Record<string, number>;
  globalOptions: unknown[];
  commands: ManifestCommand[];
}

/** JSON-RPC lines for stdin. */
function lines(...messages: Array<Record<string, unknown>>): string {
  return messages.map((message) => `${JSON.stringify(message)}\n`).join('');
}

function initialize(id: number): Record<string, unknown> {
  return { jsonrpc: '2.0', id, method: 'initialize', params: { protocolVersion: PROTOCOL, capabilities: {}, clientInfo: { name: 'acceptance', version: '1' } } };
}

const INITIALIZED = { jsonrpc: '2.0', method: 'notifications/initialized' };

/** Every stdout line of a proxy run, parsed; fails on a line that is not JSON-RPC. */
function answers(result: Run): Array<Record<string, unknown>> {
  return result.stdout
    .split('\n')
    .filter((line) => line !== '')
    .map((line) => {
      const parsed = JSON.parse(line) as Record<string, unknown>;
      expect(parsed.jsonrpc, line).toBe('2.0');
      return parsed;
    });
}

function answerOf(all: Array<Record<string, unknown>>, id: number | null): Record<string, unknown> {
  const found = all.find((answer) => answer.id === id);
  expect(found, `an answer with id ${String(id)}`).toBeDefined();
  return found as Record<string, unknown>;
}

/** Runs `kelta mcp serve` with `stdin` (then EOF) and the given connection or profile. */
function serve(stdin: string, options: { dir?: string; env?: Record<string, string>; args?: string[] } = {}): Promise<Run> {
  return run(['mcp', 'serve', ...(options.args ?? [])], { dir: options.dir ?? configDir(), env: options.env ?? connection(admin.token ?? ''), stdin, timeoutMs: 180_000 });
}

async function settleFixture(description: string, check: () => Promise<boolean>): Promise<void> {
  if (!await until(check, (ok) => ok, 30_000)) throw new Error(`timed out: ${description}`);
}

/** A user collection with one STRING field, served; returns its id and name. */
async function createCollection(request: APIRequestContext): Promise<{ id: string; name: string; recordAccessGrant?: string }> {
  const name = uniqueName('acc_types');
  const made = await withCollectionPrefix(name, (idPrefix) => call(request, admin, 'POST', '/api/collections', { data: { type: 'collections', attributes: { name, displayName: `Types ${name}`, idPrefix } } }));
  expect(made.status, show(made)).toBe(201);
  const id = resourceOf(made).id;
  const recordAccessGrant = await grantOwnedRecordAccess(
    (method, path, body) => call(request, admin, method, path, body), settleFixture,
    sliceBuilt('p2/14'), { id, name }, { canRead: true },
  );
  await addField(request, id, 'title');
  const served = await until(() => call(request, admin, 'GET', `/api/${name}?page[size]=1`), (result) => result.status === 200, 30_000);
  expect(served.status, show(served)).toBe(200);
  return { id, name, recordAccessGrant };
}

async function addField(request: APIRequestContext, collectionId: string, field: string): Promise<void> {
  const added = await call(request, admin, 'POST', '/api/fields', {
    // A reference is a relationship (spec p2/40 rule 4).
    data: {
      type: 'fields',
      attributes: { name: field, displayName: field, fieldType: 'STRING' },
      relationships: { collectionId: { data: { type: 'collections', id: collectionId } } },
    },
  });
  expect(added.status, show(added)).toBe(201);
}

// ---------------------------------------------------------------------------------------------
// The manifest and docs (C1–C5).
// ---------------------------------------------------------------------------------------------

test.describe('P5.22 kn-cli: manifest and docs', forSlice('p5/22'), () => {
  test('manifest describes every command offline, with the binary version and the exit codes', async () => {
    // No profile, no connection: the manifest needs neither.
    const manifest = json<CommandManifest>(await run(['manifest', '--output', 'text'], { dir: configDir() }));
    expect(manifest.manifestVersion).toBe(1);
    const version = await run(['--version'], { dir: configDir() });
    expect(manifest.cli.version).toBe(version.stdout.trim());
    expect(manifest.exitCodes).toMatchObject({ ok: 0, usage: 2, auth: 3 });
    const names = manifest.commands.map((command) => command.command);
    for (const expected of ['kelta auth login', 'kelta api', 'kelta manifest', 'kelta docs', 'kelta mcp serve', 'kelta mcp install', 'kelta sdk types', 'kelta config', 'kelta records']) {
      expect(names, expected).toContain(expected);
    }
    expect(new Set(names).size).toBe(names.length);
    const api = manifest.commands.find((command) => command.command === 'kelta api') as ManifestCommand;
    expect(api.dangerous).toBe(true);
    expect(api.requiresSession).toBe(true);
    const manifestCommand = manifest.commands.find((command) => command.command === 'kelta manifest') as ManifestCommand;
    expect(manifestCommand.requiresSession).toBe(false);
  });

  test('manifest --group keeps one group; an unknown group exits 2', async () => {
    const mcp = json<CommandManifest>(await run(['manifest', '--group', 'mcp'], { dir: configDir() }));
    expect(mcp.commands.map((command) => command.command).sort()).toEqual(['kelta mcp install', 'kelta mcp serve']);
    const unknown = await run(['manifest', '--group', 'no-such-group'], { dir: configDir() });
    expect(unknown.status).toBe(2);
    expect(firstError(unknown).code).toBe('INVALID_ARGUMENTS');
  });

  test('every command has an example, and every example names a command of the manifest', async () => {
    const manifest = json<CommandManifest>(await run(['manifest'], { dir: configDir() }));
    const names = manifest.commands.map((command) => command.command);
    for (const command of manifest.commands) {
      expect(command.examples.length, command.command).toBeGreaterThan(0);
      for (const example of [...command.examples, ...(command.verbs ?? []).flatMap((verb) => verb.examples)]) {
        expect(example.command.startsWith('kelta '), example.command).toBe(true);
        expect(example.command.includes('\n'), example.command).toBe(false);
        expect(example.description.length, example.command).toBeGreaterThan(0);
        const owner = names.filter((name) => example.command === name || example.command.startsWith(`${name} `));
        expect(owner, `${example.command} names a command`).toContain(command.command);
      }
    }
  });

  test('config and records describe their verbs, and the manifest is the same for two tenants', async () => {
    const asA = await run(['manifest'], { dir: configDir(), env: connection(admin.token ?? '') });
    const manifest = json<CommandManifest>(asA);
    const verbsOf = (name: string): string[] => (manifest.commands.find((command) => command.command === name)?.verbs ?? []).map((verb) => verb.command);
    expect(verbsOf('kelta config')).toEqual(expect.arrayContaining(['kelta config <type> list', 'kelta config <type> get', 'kelta config <type> schema', 'kelta config <type> apply', 'kelta config <type> delete']));
    expect(verbsOf('kelta records')).toEqual(expect.arrayContaining(['kelta records list', 'kelta records get', 'kelta records create', 'kelta records update', 'kelta records delete', 'kelta records search']));
    if (tenantB !== null) {
      const asB = await run(['manifest'], { dir: configDir(), env: { KN_BASE_URL: tenantB.base, KN_API_TOKEN: registerSecret(tenantB.token ?? '') } });
      expect(asB.stdout).toBe(asA.stdout);
    }
  });

  test('docs lists its topics and prints the agent guide; an unknown topic exits 2', async () => {
    const list = await run(['docs'], { dir: configDir() });
    expect(list.status, list.stderr).toBe(0);
    for (const topic of ['agent', 'mcp', 'commands']) expect(list.stdout).toMatch(new RegExp(`^${topic} — .+$`, 'm'));
    expect((await run(['docs', 'list'], { dir: configDir() })).stdout).toBe(list.stdout);
    const agent = await run(['docs', 'agent'], { dir: configDir() });
    expect(agent.status, agent.stderr).toBe(0);
    expect(agent.stdout).toMatch(/^# /m);
    expect(agent.stdout).toContain('kelta manifest');
    const one = json<{ topic: string; title: string; markdown: string }>(await run(['docs', 'agent', '--output', 'json'], { dir: configDir() }));
    expect(one.topic).toBe('agent');
    expect(one.markdown.trim()).toBe(agent.stdout.trim());
    const unknown = await run(['docs', 'no-such-topic'], { dir: configDir() });
    expect(unknown.status).toBe(2);
    expect(firstError(unknown).code).toBe('INVALID_ARGUMENTS');
    expect(firstError(unknown).detail ?? '').toContain('agent');
  });
});

// ---------------------------------------------------------------------------------------------
// mcp serve (C6–C10).
// ---------------------------------------------------------------------------------------------

test.describe('P5.22 kn-cli: mcp serve', forSlice('p5/22'), () => {
  // A user collection, so the record tools are in the catalog (spec p5/14 C11 drops a tool with an empty enum).
  let scratch: Scratch | null = null;

  test.beforeAll(async ({ request }) => {
    await ensureInstalled(request, admin);
    scratch = await scratchCollection(request, admin, uniqueName('acc_proxy'), ['title']);
  });

  test.afterAll(async ({ request }) => {
    await dropScratch(request, admin, scratch);
  });

  test('mcp serve proxies initialize, tools/list and tools/call to kn-mcp', async () => {
    const result = await serve(
      lines(initialize(1), INITIALIZED, { jsonrpc: '2.0', id: 2, method: 'tools/list' }, { jsonrpc: '2.0', id: 'three', method: 'tools/call', params: { name: 'list_collections', arguments: {} } }),
    );
    expect(result.status, result.stderr).toBe(0);
    const all = answers(result);
    expect(all).toHaveLength(3);
    const init = answerOf(all, 1).result as Record<string, unknown>;
    expect(init.protocolVersion).toBe(PROTOCOL);
    expect((init.serverInfo as Record<string, unknown>).name).toBeTruthy();
    const tools = ((answerOf(all, 2).result as Record<string, unknown>).tools as Array<{ name: string }>).map((tool) => tool.name);
    expect(tools).toEqual(expect.arrayContaining(['list_collections', 'describe_collection', 'list_records', 'get_record']));
    const called = all.find((answer) => answer.id === 'three') as Record<string, unknown>;
    expect(called.error, JSON.stringify(called)).toBeUndefined();
    expect((called.result as Record<string, unknown>).isError ?? false).toBe(false);
    expect(result.stderr).toContain(env.baseUrl);
  });

  test('mcp serve writes nothing for a notification and only JSON-RPC lines on stdout', async () => {
    const result = await serve(lines(initialize(1), INITIALIZED, { jsonrpc: '2.0', method: 'notifications/cancelled', params: { requestId: 99 } }, { jsonrpc: '2.0', id: 2, method: 'ping' }));
    expect(result.status, result.stderr).toBe(0);
    const all = answers(result);
    expect(all.map((answer) => answer.id)).toEqual(expect.arrayContaining([1, 2]));
    expect(all).toHaveLength(2);
    expect(answerOf(all, 2).result).toEqual({});
  });

  test('mcp serve answers a line that is not JSON with -32700 and keeps serving', async () => {
    const result = await serve(`${lines(initialize(1))}{not json\n[1,2]\n${lines({ jsonrpc: '2.0', id: 2, method: 'ping' })}`);
    expect(result.status, result.stderr).toBe(0);
    const all = answers(result);
    // Bad JSON is a parse error; JSON that is not one object is an invalid request (C8).
    const local = all.filter((answer) => answer.id === null).map((answer) => (answer.error as { code: number }).code);
    expect(local.sort()).toEqual([-32700, -32600].sort());
    expect(answerOf(all, 2).result).toEqual({});
  });

  test('mcp serve with no session exits 3 before reading stdin', async () => {
    const result = await serve(lines(initialize(1)), { env: {} });
    expect(result.status).toBe(3);
    expect(firstError(result).code).toBe('AUTH_REQUIRED');
    expect(result.stdout).toBe('');
  });

  test('mcp serve with a revoked token answers each request with a JSON-RPC error and never prints the token', async ({ request }) => {
    const pat = await mintPat(request, admin, new Date(Date.now() + 86_400_000));
    const revoked = await call(request, admin, 'DELETE', `/api/me/tokens/${pat.id}`);
    expect(revoked.status, show(revoked)).toBe(204);
    // Revocation reaches the edge asynchronously (spec p1/09b C10): wait until the PAT is refused.
    await until(() => call(request, { ...admin, token: pat.token }, 'GET', '/api/me'), (result) => result.status === 401, 30_000);
    const result = await serve(lines(initialize(1), { jsonrpc: '2.0', id: 2, method: 'tools/list' }), { env: connection(pat.token) });
    expect(result.status, result.stderr).toBe(0);
    const all = answers(result);
    for (const id of [1, 2]) {
      const error = answerOf(all, id).error as { code: number; message: string; data: { status: number } };
      expect(error.code).toBe(-32000);
      expect(error.data.status).toBe(401);
    }
    expect(result.stdout).not.toContain(pat.token);
    expect(result.stderr).not.toContain(pat.token);
  });

  test('mcp serve on a browser sign-in reaches kn-mcp as the signed-in user', async ({ browser }) => {
    const dir = configDir();
    await login(browser, dir);
    const result = await serve(lines(initialize(1), { jsonrpc: '2.0', id: 2, method: 'tools/list' }), { dir, env: {} });
    expect(result.status, result.stderr).toBe(0);
    const all = answers(result);
    expect(answerOf(all, 2).error).toBeUndefined();
    for (const secret of storedSecrets(dir)) {
      expect(result.stdout).not.toContain(secret);
      expect(result.stderr).not.toContain(secret);
    }
  });
});

test.describe('P8.41 kn-cli: the admin address', forSlice('p8/41'), () => {
  test.beforeAll(async ({ request }) => {
    await ensureLatest(request, admin);
  });

  test('mcp serve --admin lists plan_config', async () => {
    const messages = lines(initialize(1), INITIALIZED, { jsonrpc: '2.0', id: 2, method: 'tools/list' });
    const toolsOf = (result: Run): string[] => {
      expect(result.status, result.stderr).toBe(0);
      const tools = (answerOf(answers(result), 2).result as Record<string, unknown>).tools as Array<{ name: string }>;
      return tools.map((tool) => tool.name);
    };
    const [setup, everyday] = [await serve(messages, { args: ['--admin'] }), await serve(messages)];
    expect(toolsOf(setup)).toContain('plan_config');
    expect(toolsOf(setup)).not.toContain('create_record');
    expect(toolsOf(everyday)).not.toContain('plan_config');
    expect((answerOf(answers(setup), 1).result as { serverInfo: { name: string } }).serverInfo.name).toBe('kn-mcp-admin');
  });
});

// ---------------------------------------------------------------------------------------------
// mcp install (C11–C14).
// ---------------------------------------------------------------------------------------------

test.describe('P5.22 kn-cli: mcp install', forSlice('p5/22'), () => {
  test.describe.configure({ mode: 'serial' });

  // One signed-in profile for the install cases.
  let dir = '';

  test.beforeAll(async ({ browser, request }) => {
    await ensureInstalled(request, admin);
    dir = configDir();
    await login(browser, dir);
  });

  function install(args: string[], homeDir: string, extra: { env?: Record<string, string>; stdin?: string } = {}): Promise<Run> {
    return run(['mcp', 'install', ...args], { dir, env: { HOME: homeDir, ...(extra.env ?? {}) }, ...(extra.stdin === undefined ? {} : { stdin: extra.stdin }) });
  }

  function cursorFile(homeDir: string): string {
    return path.join(homeDir, '.cursor', 'mcp.json');
  }

  test('mcp install cursor writes a stdio entry with no secret and keeps the file\'s other servers', async () => {
    const homeDir = home();
    mkdirSync(path.join(homeDir, '.cursor'));
    const other = { command: '/usr/bin/true', args: ['x'] };
    writeFileSync(cursorFile(homeDir), JSON.stringify({ mcpServers: { other }, theme: 'dark' }, null, 2));
    chmodSync(cursorFile(homeDir), 0o640);
    const result = await install(['cursor', '--output', 'json'], homeDir);
    const out = json<{ client: string; name: string; written: string; changed: boolean }>(result);
    expect(out).toMatchObject({ client: 'cursor', name: `kn-${env.slug}`, written: cursorFile(homeDir), changed: true });
    const text = readFileSync(cursorFile(homeDir), 'utf-8');
    const config = JSON.parse(text) as { mcpServers: Record<string, { command: string; args: string[]; env?: Record<string, string> }>; theme: string };
    expect(config.theme).toBe('dark');
    expect(config.mcpServers.other).toEqual(other);
    const entry = config.mcpServers[`kn-${env.slug}`];
    expect(path.isAbsolute(entry.command)).toBe(true);
    expect(entry.args).toEqual(['mcp', 'serve', '--profile', env.slug]);
    // The harness sets KN_CONFIG_DIR and KN_CREDENTIAL_STORE on every run, so the entry carries
    // exactly those two, and the launched proxy finds the same profile (C12).
    expect(entry.env).toEqual({ KN_CONFIG_DIR: dir, KN_CREDENTIAL_STORE: 'file' });
    expect(text).not.toContain(env.baseUrl);
    for (const secret of storedSecrets(dir)) expect(text).not.toContain(secret);
  });

  test('the installed entry\'s command serves MCP', async () => {
    const homeDir = home();
    expect((await install(['cursor'], homeDir)).status).toBe(0);
    const entry = (JSON.parse(readFileSync(cursorFile(homeDir), 'utf-8')) as { mcpServers: Record<string, { command: string; args: string[] }> }).mcpServers[`kn-${env.slug}`];
    const result = await run(entry.args, { dir, binary: entry.command, env: { HOME: homeDir }, stdin: lines(initialize(1), { jsonrpc: '2.0', id: 2, method: 'tools/list' }), timeoutMs: 180_000 });
    expect(result.status, result.stderr).toBe(0);
    expect(answerOf(answers(result), 2).error).toBeUndefined();
  });

  test('mcp install over a changed entry of the same name needs --yes; an equal one changes nothing', async () => {
    const homeDir = home();
    expect((await install(['cursor'], homeDir)).status).toBe(0);
    const again = json<{ changed: boolean }>(await install(['cursor', '--output', 'json'], homeDir));
    expect(again.changed).toBe(false);
    const file = cursorFile(homeDir);
    const config = JSON.parse(readFileSync(file, 'utf-8')) as { mcpServers: Record<string, unknown> };
    config.mcpServers[`kn-${env.slug}`] = { command: '/usr/bin/true', args: [] };
    writeFileSync(file, JSON.stringify(config));
    const before = readFileSync(file, 'utf-8');
    const refused = await install(['cursor'], homeDir);
    expect(refused.status).toBe(2);
    expect(firstError(refused).code).toBe('CONFIRMATION_REQUIRED');
    expect(readFileSync(file, 'utf-8')).toBe(before);
    expect((await install(['cursor', '--yes'], homeDir)).status).toBe(0);
    const replaced = (JSON.parse(readFileSync(file, 'utf-8')) as { mcpServers: Record<string, { args: string[] }> }).mcpServers[`kn-${env.slug}`];
    expect(replaced.args).toEqual(['mcp', 'serve', '--profile', env.slug]);
  });

  test('mcp install on a file that is not one JSON object changes nothing and exits 1', async () => {
    const homeDir = home();
    mkdirSync(path.join(homeDir, '.cursor'));
    for (const content of ['// a comment\n{"mcpServers": {}}\n', '[1, 2]\n', '{"mcpServers": {']) {
      writeFileSync(cursorFile(homeDir), content);
      const result = await install(['cursor'], homeDir);
      expect(result.status, content).toBe(1);
      expect(firstError(result).code).toBe('CLIENT_CONFIG_INVALID');
      expect(readFileSync(cursorFile(homeDir), 'utf-8')).toBe(content);
    }
  });

  test('mcp install with an environment connection exits 2 and writes nothing', async () => {
    const homeDir = home();
    const result = await run(['mcp', 'install', 'cursor'], { dir: configDir(), env: { HOME: homeDir, ...connection(admin.token ?? '') } });
    expect(result.status).toBe(2);
    expect(firstError(result).code).toBe('PROFILE_REQUIRED');
    expect(existsSync(cursorFile(homeDir))).toBe(false);
  });

  test('mcp install --print and generic write nothing', async () => {
    const homeDir = home();
    const printed = await install(['cursor', '--print'], homeDir);
    expect(printed.status, printed.stderr).toBe(0);
    expect(printed.stdout).toContain('"mcp"');
    expect(printed.stdout).toContain(`"${env.slug}"`);
    expect(existsSync(cursorFile(homeDir))).toBe(false);
    const generic = await install(['generic'], homeDir);
    expect(generic.status, generic.stderr).toBe(0);
    const entry = JSON.parse(generic.stdout) as { command: string; args: string[] };
    expect(entry.args).toEqual(['mcp', 'serve', '--profile', env.slug]);
    expect(existsSync(path.join(homeDir, '.cursor'))).toBe(false);
    const unknown = await install(['no-such-client'], homeDir);
    expect(unknown.status).toBe(2);
    expect(firstError(unknown).code).toBe('INVALID_ARGUMENTS');
  });

  test('mcp install claude-code runs the client\'s own command without a shell', async () => {
    const homeDir = home();
    // A stand-in `claude` on PATH that records its argv, one argument per line.
    const bin = path.join(homeDir, 'bin');
    mkdirSync(bin);
    const record = path.join(homeDir, 'argv.txt');
    writeFileSync(path.join(bin, 'claude'), `#!/bin/sh\nfor a in "$@"; do printf '%s\\n' "$a"; done > '${record}'\n`);
    chmodSync(path.join(bin, 'claude'), 0o755);
    const result = await install(['claude-code', '--name', 'kn-acc; touch pwned'], homeDir, { env: { PATH: `${bin}:${process.env.PATH ?? ''}` } });
    // The name is refused before anything runs: names are 1-64 of [A-Za-z0-9._-], starting with a letter or digit.
    expect(result.status).toBe(2);
    const option = await install(['claude-code', '--name', '--scope=project'], homeDir, { env: { PATH: `${bin}:${process.env.PATH ?? ''}` } });
    expect(option.status).toBe(2);
    expect(existsSync(record)).toBe(false);
    const ok = await install(['claude-code'], homeDir, { env: { PATH: `${bin}:${process.env.PATH ?? ''}` } });
    expect(ok.status, ok.stderr).toBe(0);
    const argv = readFileSync(record, 'utf-8').split('\n').filter((line) => line !== '');
    expect(argv.slice(0, 4)).toEqual(['mcp', 'add-json', '--scope', 'user']);
    expect(argv[4]).toBe(`kn-${env.slug}`);
    const entry = JSON.parse(argv[5] as string) as { command: string; args: string[] };
    expect(entry.args).toEqual(['mcp', 'serve', '--profile', env.slug]);
    expect(path.isAbsolute(entry.command)).toBe(true);
    expect(existsSync(path.join(homeDir, 'pwned'))).toBe(false);
    for (const secret of storedSecrets(dir)) expect(argv.join('\n')).not.toContain(secret);
  });
});

// ---------------------------------------------------------------------------------------------
// sdk types (C15).
// ---------------------------------------------------------------------------------------------

test.describe('P5.22 kn-cli: sdk types', forSlice('p5/22'), () => {
  test('sdk types writes the tenant\'s types, and --check finds them stale after a field is added', async ({ request }) => {
    const collection = await createCollection(request);
    try {
      const work = mkdtempSync(path.join(tmpdir(), 'kn-p5-22-types-'));
      const out = path.join(work, 'kn-types.ts');
      const asAdmin = connection(admin.token ?? '');
      const written = json<{ file: string; collections: Array<{ name: string; schemaHash: string }>; changed: boolean }>(
        await run(['sdk', 'types', '--out', out, '--output', 'json'], { dir: configDir(), env: asAdmin }),
      );
      expect(written.changed).toBe(true);
      expect(written.collections.map((entry) => entry.name)).toContain(collection.name);
      const text = readFileSync(out, 'utf-8');
      const prefix = collection.name.split(/[-_]/).map((part) => part.charAt(0).toUpperCase() + part.slice(1)).join('');
      expect(text).toContain(`${prefix}Record`);
      expect(text).toContain(`${prefix}Create`);
      const hash = written.collections.find((entry) => entry.name === collection.name)?.schemaHash ?? '';
      expect(text).toContain(hash);
      expect(text).not.toContain(admin.token ?? '');

      const fresh = await run(['sdk', 'types', '--out', out, '--check'], { dir: configDir(), env: asAdmin });
      expect(fresh.status, fresh.stderr).toBe(0);
      await addField(request, collection.id, 'note');
      const stale = await until(
        () => run(['sdk', 'types', '--out', out, '--check'], { dir: configDir(), env: asAdmin }),
        (result) => result.status !== 0,
        30_000,
      );
      expect(stale.status).toBe(1);
      expect(firstError(stale).code).toBe('TYPES_STALE');
      expect(readFileSync(out, 'utf-8')).toBe(text);
    } finally {
      try {
        if (collection.recordAccessGrant !== undefined) await releaseOwnedRecordAccess(
          (method, path, body) => call(request, admin, method, path, body), settleFixture, collection.recordAccessGrant,
        );
      } finally {
        await call(request, admin, 'DELETE', `/api/collections/${collection.id}?confirmDestructive=true`);
      }
    }
  });

  test('sdk types without a session exits 3; --schemas needs none', async () => {
    const work = mkdtempSync(path.join(tmpdir(), 'kn-p5-22-types-'));
    const out = path.join(work, 'kn-types.ts');
    const refused = await run(['sdk', 'types', '--out', out], { dir: configDir() });
    expect(refused.status).toBe(3);
    expect(firstError(refused).code).toBe('AUTH_REQUIRED');
    expect(existsSync(out)).toBe(false);
    const schemas = path.join(work, 'schemas');
    mkdirSync(schemas);
    writeFileSync(
      path.join(schemas, 'acc-notes.schema.json'),
      JSON.stringify({ 'x-kn-type': 'acc-notes', title: 'acc-notes', type: 'object', properties: { title: { type: 'string' } }, required: ['title'], 'x-kn-order': ['title'] }),
    );
    const offline = await run(['sdk', 'types', '--schemas', schemas, '--out', out], { dir: configDir() });
    expect(offline.status, offline.stderr).toBe(0);
    expect(readFileSync(out, 'utf-8')).toContain('AccNotesRecord');
  });
});
