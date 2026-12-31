import {
  chmodSync,
  existsSync,
  mkdirSync,
  readdirSync,
  readFileSync,
  realpathSync,
  statSync,
  symlinkSync,
  writeFileSync,
} from 'node:fs';
import path from 'node:path';

import { describe, expect, it } from 'vitest';

import type { BuildInfo } from '../../build.ts';
import { DEV, FakePlatform, type FakeRuntime, fakeRuntime, json, RELEASE, SLUG } from '../../testing/fakes.ts';
import { browserLogin, cli, storedRecord } from '../../testing/seed.ts';

interface World {
  rt: FakeRuntime;
  platform: FakePlatform;
  home: string;
  mcpStatus: { value: number };
}

async function world(env: Record<string, string> = {}): Promise<World> {
  const platform = new FakePlatform();
  const mcpStatus = { value: 200 };
  platform.extra = async (request) => {
    if ([`/${SLUG}/modules/kn-mcp`, `/${SLUG}/modules/kn-mcp/admin`].includes(new URL(request.url).pathname)) {
      if (!platform.authorized(request)) return json({ errors: [{ status: '401' }] }, 401);
      if (mcpStatus.value !== 200)
        return json({ errors: [{ status: String(mcpStatus.value), code: 'X' }] }, mcpStatus.value);
      return new Response(`event: message\ndata: ${JSON.stringify({ jsonrpc: '2.0', id: 1, result: {} })}\n\n`, {
        headers: { 'Content-Type': 'text/event-stream' },
      });
    }
    return new Response(null, { status: 599 });
  };
  const rt = fakeRuntime({ handler: platform.handler, env: { KN_CREDENTIAL_STORE: 'file', ...env } });
  if ((await browserLogin(rt)) !== 0) throw new Error('sign-in failed');
  rt.captured.out = '';
  rt.captured.err = '';
  rt.requests.length = 0;
  return { rt, platform, home: path.dirname(rt.dir), mcpStatus };
}

const cursorFile = (w: World): string => path.join(w.home, '.cursor', 'mcp.json');

// biome-ignore lint/suspicious/noExplicitAny: parsed JSON in a test, read by member
type Json = Record<string, any>;

function readJson(file: string): Json {
  return JSON.parse(readFileSync(file, 'utf-8')) as Json;
}

function errorOf(rt: FakeRuntime): { code: string; detail: string; meta?: Record<string, unknown> } {
  return (
    JSON.parse(
      rt.captured.err
        .split('\n')
        .filter((l) => l.startsWith('{'))
        .pop() ?? '{}',
    ) as {
      errors: Array<{ code: string; detail: string }>;
    }
  ).errors[0] as { code: string; detail: string };
}

async function install(w: World, argv: string[], build: BuildInfo = RELEASE): Promise<number> {
  return cli(w.rt, ['mcp', 'install', ...argv], build);
}

const ARGS = ['mcp', 'serve', '--profile', SLUG];

describe('kelta mcp install (kn-dev spec p5/22 C12)', () => {
  it('absolute path of the binary', async () => {
    const w = await world();
    const real = path.join(w.home, 'bin', 'kelta-linux-x64');
    mkdirSync(path.dirname(real));
    writeFileSync(real, '');
    symlinkSync(real, path.join(w.home, 'bin', 'kelta'));
    w.rt.process.execPath = path.join(w.home, 'bin', 'kelta');
    expect(await install(w, ['cursor'])).toBe(0);
    const entry = readJson(cursorFile(w)).mcpServers[`kn-${SLUG}`];
    expect(entry).toEqual({
      // The temporary directory may be behind a link itself: macOS's /var is /private/var.
      command: realpathSync(real),
      args: ARGS,
      env: { KN_CONFIG_DIR: w.rt.dir, KN_CREDENTIAL_STORE: 'file' },
    });
  });

  it('dev build writes kelta', async () => {
    const w = await world();
    expect(await install(w, ['cursor'], DEV)).toBe(0);
    expect(readJson(cursorFile(w)).mcpServers[`kn-${SLUG}`].command).toBe('kelta');
    expect(w.rt.captured.err).toContain('not a compiled build');
  });

  it('PROFILE_REQUIRED', async () => {
    const w = await world();
    w.rt.env = { ...w.rt.env, KN_BASE_URL: `https://kelta.example/${SLUG}`, KN_API_TOKEN: 'klt_x' };
    // The default profile exists, but the environment connection wins (spec p5/19 R7).
    expect(await install(w, ['cursor'])).toBe(2);
    expect(errorOf(w.rt).code).toBe('PROFILE_REQUIRED');
    expect(existsSync(cursorFile(w))).toBe(false);
    expect(w.rt.requests).toEqual([]);
  });

  it('creates 0700/0600 under ~', async () => {
    const w = await world();
    expect(await install(w, ['cursor', '--output', 'json'])).toBe(0);
    expect(JSON.parse(w.rt.captured.out)).toEqual({
      client: 'cursor',
      name: `kn-${SLUG}`,
      written: cursorFile(w),
      ran: null,
      changed: true,
    });
    expect(statSync(path.dirname(cursorFile(w))).mode & 0o777).toBe(0o700);
    expect(statSync(cursorFile(w)).mode & 0o777).toBe(0o600);
    expect(readFileSync(cursorFile(w), 'utf-8').endsWith('}\n')).toBe(true);
  });

  it('CLIENT_CONFIG_INVALID on comments', async () => {
    const w = await world();
    mkdirSync(path.dirname(cursorFile(w)));
    for (const content of ['// note\n{"mcpServers": {}}\n', '[1]\n', '{"mcpServers": 3}\n', '{']) {
      writeFileSync(cursorFile(w), content);
      w.rt.captured.err = '';
      expect(await install(w, ['cursor'])).toBe(1);
      const error = errorOf(w.rt);
      expect(error.code).toBe('CLIENT_CONFIG_INVALID');
      expect(error.detail).toContain('"args"');
      expect(readFileSync(cursorFile(w), 'utf-8')).toBe(content);
    }
  });

  it('keeps keys and order', async () => {
    const w = await world();
    mkdirSync(path.dirname(cursorFile(w)));
    const before = {
      theme: 'dark',
      mcpServers: { zeta: { command: 'z' }, alpha: { command: 'a' } },
      last: [1, { b: 2, a: 1 }],
    };
    writeFileSync(cursorFile(w), JSON.stringify(before));
    expect(await install(w, ['cursor'])).toBe(0);
    const after = readJson(cursorFile(w));
    expect(Object.keys(after)).toEqual(['theme', 'mcpServers', 'last']);
    expect(Object.keys(after.mcpServers)).toEqual(['zeta', 'alpha', `kn-${SLUG}`]);
    expect(after.last).toEqual(before.last);
    expect(readFileSync(cursorFile(w), 'utf-8')).toBe(
      `${JSON.stringify({ ...before, mcpServers: after.mcpServers }, null, 2)}\n`,
    );
  });

  it('temp file and rename, mode kept, no symlink followed', async () => {
    const w = await world();
    mkdirSync(path.dirname(cursorFile(w)));
    writeFileSync(cursorFile(w), '{}');
    chmodSync(cursorFile(w), 0o640);
    const inode = statSync(cursorFile(w)).ino;
    expect(await install(w, ['cursor'])).toBe(0);
    expect(statSync(cursorFile(w)).mode & 0o777).toBe(0o640);
    expect(statSync(cursorFile(w)).ino).not.toBe(inode);
    expect(readdirSync(path.dirname(cursorFile(w)))).toEqual(['mcp.json']);
  });

  it('consent for a changed entry', async () => {
    const w = await world();
    expect(await install(w, ['cursor'])).toBe(0);
    const config = readJson(cursorFile(w));
    config.mcpServers[`kn-${SLUG}`] = { command: '/bin/true', args: [] };
    writeFileSync(cursorFile(w), JSON.stringify(config));
    const before = readFileSync(cursorFile(w), 'utf-8');
    expect(await install(w, ['cursor'])).toBe(2);
    expect(errorOf(w.rt).code).toBe('CONFIRMATION_REQUIRED');
    expect(readFileSync(cursorFile(w), 'utf-8')).toBe(before);
    w.rt.tty = { stdin: true, stdout: true, stderr: true };
    w.rt.confirmAnswer = false;
    expect(await install(w, ['cursor'])).toBe(2);
    expect(readFileSync(cursorFile(w), 'utf-8')).toBe(before);
    w.rt.confirmAnswer = true;
    expect(await install(w, ['cursor'])).toBe(0);
    expect(readJson(cursorFile(w)).mcpServers[`kn-${SLUG}`].args).toEqual(ARGS);
  });

  it('equal entry is a no-op', async () => {
    const w = await world();
    expect(await install(w, ['cursor'])).toBe(0);
    const inode = statSync(cursorFile(w)).ino;
    w.rt.captured.out = '';
    expect(await install(w, ['cursor', '--output', 'json'])).toBe(0);
    expect(JSON.parse(w.rt.captured.out).changed).toBe(false);
    expect(statSync(cursorFile(w)).ino).toBe(inode);
  });

  it('command clients run without a shell, 30 s deadline, no KN_API_TOKEN in their environment', async () => {
    const w = await world({
      KN_API_TOKEN: 'klt_secret',
      KN_BASE_URL: `https://kelta.example/${SLUG}`,
      PATH: '/usr/bin',
    });
    expect(await cli(w.rt, ['--profile', SLUG, 'mcp', 'install', 'claude-code', '--output', 'json'])).toBe(0);
    expect(w.rt.children).toHaveLength(1);
    const [child] = w.rt.children;
    expect(child?.command).toBe('claude');
    expect(child?.args.slice(0, 5)).toEqual(['mcp', 'add-json', '--scope', 'user', `kn-${SLUG}`]);
    expect(JSON.parse(child?.args[5] as string)).toEqual({
      type: 'stdio',
      command: '/nonexistent/kelta',
      args: ARGS,
      env: { KN_CONFIG_DIR: w.rt.dir, KN_CREDENTIAL_STORE: 'file' },
    });
    expect(child?.timeoutMs).toBe(30_000);
    expect(child?.env.KN_API_TOKEN).toBeUndefined();
    expect(child?.env.KN_BASE_URL).toBeUndefined();
    expect(child?.env.PATH).toBe('/usr/bin');
    expect(JSON.parse(w.rt.captured.out).ran[0]).toBe('claude');
    // A failing add, without --yes, says how to replace it.
    w.rt.childOutcome = () => ({ kind: 'exited', code: 1, stderr: 'already exists' });
    expect(await cli(w.rt, ['--profile', SLUG, 'mcp', 'install', 'claude-code'])).toBe(1);
    const error = errorOf(w.rt);
    expect(error.code).toBe('CLIENT_COMMAND_FAILED');
    expect(error.detail).toContain('already exists');
    expect(error.meta?.hint).toContain('--yes');
  });

  it('--yes runs remove then add', async () => {
    const w = await world();
    w.rt.childOutcome = (_c, args) =>
      args[1] === 'remove' ? { kind: 'exited', code: 1, stderr: 'none' } : { kind: 'exited', code: 0, stderr: '' };
    expect(await install(w, ['claude-code', '--yes'])).toBe(0);
    expect(w.rt.children.map((c) => c.args[1])).toEqual(['remove', 'add-json']);
    expect(w.rt.children[0]?.args).toEqual(['mcp', 'remove', '--scope', 'user', `kn-${SLUG}`]);
  });

  it('a leading - in --name is refused', async () => {
    const w = await world();
    for (const name of ['--scope=project', '-x', '.hidden', 'a b', 'kn;touch', 'x'.repeat(65), '']) {
      expect(await install(w, ['claude-code', '--name', name]), name).toBe(2);
      expect(errorOf(w.rt).code).toBe('INVALID_ARGUMENTS');
    }
    expect(w.rt.children).toEqual([]);
    expect(w.rt.requests).toEqual([]);
    expect(await install(w, ['claude-code', '--name', 'kn.prod_1'])).toBe(0);
    expect(w.rt.children[0]?.args[4]).toBe('kn.prod_1');
  });

  it('a symlinked file is refused and the entry printed', async () => {
    const w = await world();
    mkdirSync(path.dirname(cursorFile(w)));
    const target = path.join(w.home, 'elsewhere.json');
    writeFileSync(target, '{}');
    symlinkSync(target, cursorFile(w));
    expect(await install(w, ['cursor'])).toBe(1);
    const error = errorOf(w.rt);
    expect(error.code).toBe('CLIENT_CONFIG_INVALID');
    expect(error.detail).toContain(`"kn-${SLUG}"`);
    expect(readFileSync(target, 'utf-8')).toBe('{}');
  });

  it('env holds only KN_CONFIG_DIR and KN_CREDENTIAL_STORE', async () => {
    const w = await world({ HOME: '/h', KN_CLI_REFRESH_SKEW_SECONDS: '60', KN_UPDATE_CHECK: '0' });
    expect(await install(w, ['cursor'])).toBe(0);
    expect(readJson(cursorFile(w)).mcpServers[`kn-${SLUG}`].env).toEqual({
      KN_CONFIG_DIR: w.rt.dir,
      KN_CREDENTIAL_STORE: 'file',
    });
    const text = readFileSync(cursorFile(w), 'utf-8');
    expect(text).not.toContain('kelta.example');
    const record = storedRecord(w.rt);
    for (const secret of [record?.accessToken, record?.refreshToken]) {
      if (secret !== undefined) expect(text).not.toContain(secret);
    }
  });

  it('CLIENT_NOT_FOUND prints the argv', async () => {
    const w = await world();
    w.rt.childOutcome = () => ({ kind: 'not-found' });
    expect(await install(w, ['claude-code'])).toBe(1);
    const error = errorOf(w.rt);
    expect(error.code).toBe('CLIENT_NOT_FOUND');
    expect(error.detail).toContain('["claude","mcp","add-json"');
  });

  it('CLIENT_NOT_ON_THIS_OS', async () => {
    const w = await world();
    expect(await install(w, ['claude-desktop'])).toBe(2);
    expect(errorOf(w.rt).code).toBe('CLIENT_NOT_ON_THIS_OS');
    expect(w.rt.requests).toEqual([]);
    w.rt.process.platform = 'darwin';
    expect(await install(w, ['claude-desktop'])).toBe(0);
    expect(existsSync(path.join(w.home, 'Library/Application Support/Claude/claude_desktop_config.json'))).toBe(true);
  });

  it('--print', async () => {
    const w = await world();
    expect(await install(w, ['cursor', '--print'])).toBe(0);
    expect(JSON.parse(w.rt.captured.out).args).toEqual(ARGS);
    expect(existsSync(path.dirname(cursorFile(w)))).toBe(false);
    w.rt.captured.out = '';
    expect(await install(w, ['generic'])).toBe(0);
    expect(JSON.parse(w.rt.captured.out)).toMatchObject({ command: '/nonexistent/kelta', args: ARGS });
    w.rt.captured.out = '';
    expect(await install(w, ['claude-code', '--print'])).toBe(0);
    expect(JSON.parse(w.rt.captured.out).slice(0, 3)).toEqual(['claude', 'mcp', 'add-json']);
    expect(w.rt.children).toEqual([]);
    expect(w.rt.requests).toEqual([]);
    expect(await install(w, ['nope'])).toBe(2);
    expect(errorOf(w.rt).detail).toContain('claude-code, claude-desktop, cursor, vscode, generic');
  });

  // kn-dev spec p8/41 R29.
  it('--admin writes its own entry beside the first', async () => {
    const w = await world();
    const base = `https://kelta.example/${SLUG}/modules/kn-mcp`;
    expect(await install(w, ['cursor'])).toBe(0);
    const first = readJson(cursorFile(w)).mcpServers[`kn-${SLUG}`];
    // No consent is asked: the default name is another one.
    expect(await install(w, ['cursor', '--admin'])).toBe(0);
    const { mcpServers } = readJson(cursorFile(w));
    expect(Object.keys(mcpServers)).toEqual([`kn-${SLUG}`, `kn-${SLUG}-admin`]);
    expect(mcpServers[`kn-${SLUG}`]).toEqual(first);
    expect(mcpServers[`kn-${SLUG}-admin`]).toEqual({ ...first, args: [...ARGS, '--admin'] });
    // Each check went to the entry's own address.
    expect(w.rt.requests.map((r) => r.url)).toEqual([base, `${base}/admin`]);
    // A client's own command gets the same name and entry; --name still wins.
    expect(await install(w, ['claude-code', '--admin'])).toBe(0);
    expect(w.rt.children[0]?.args[4]).toBe(`kn-${SLUG}-admin`);
    expect(JSON.parse(w.rt.children[0]?.args[5] as string).args).toEqual([...ARGS, '--admin']);
    expect(await install(w, ['claude-code', '--admin', '--name', 'setup'])).toBe(0);
    expect(w.rt.children[1]?.args[4]).toBe('setup');
  });

  it('--admin takes no value', async () => {
    const w = await world();
    expect(await install(w, ['cursor', '--admin=https://elsewhere.example/'])).toBe(2);
    expect(existsSync(cursorFile(w))).toBe(false);
    expect(w.rt.requests).toEqual([]);
  });

  it('vscode writes the project file under /servers', async () => {
    const w = await world();
    expect(await install(w, ['vscode'])).toBe(0);
    const file = path.join(w.home, '.vscode', 'mcp.json');
    expect(readJson(file).servers[`kn-${SLUG}`]).toMatchObject({ type: 'stdio', args: ARGS });
  });
});

describe('the endpoint check (kn-dev spec p5/22 C13)', () => {
  it('404 is MCP_NOT_INSTALLED and writes nothing', async () => {
    const w = await world();
    w.mcpStatus.value = 404;
    expect(await install(w, ['cursor'])).toBe(4);
    expect(errorOf(w.rt).code).toBe('MCP_NOT_INSTALLED');
    expect(existsSync(cursorFile(w))).toBe(false);
    w.mcpStatus.value = 403;
    expect(await install(w, ['claude-code'])).toBe(1);
    expect(w.rt.children).toEqual([]);
    const sent = w.rt.requests.filter((r) => r.url.endsWith('/modules/kn-mcp'));
    expect(JSON.parse(sent[0]?.body ?? '{}').method).toBe('initialize');
  });

  it('404 at the admin address says kn-mcp may need an upgrade', async () => {
    const w = await world();
    w.mcpStatus.value = 404;
    expect(await install(w, ['cursor', '--admin'])).toBe(4);
    expect(errorOf(w.rt).code).toBe('MCP_NOT_INSTALLED');
    expect(errorOf(w.rt).detail).toContain('admin address');
    expect(existsSync(cursorFile(w))).toBe(false);
  });

  it('--no-check sends nothing', async () => {
    const w = await world();
    w.mcpStatus.value = 404;
    expect(await install(w, ['cursor', '--no-check'])).toBe(0);
    expect(w.rt.requests).toEqual([]);
  });

  it('no session is AUTH_REQUIRED', async () => {
    const rt = fakeRuntime();
    expect(await cli(rt, ['mcp', 'install', 'cursor'])).toBe(3);
  });
});
