/**
 * `kelta mcp install <client>` (kn-dev spec p5/22 C11–C14): the client's configuration entry
 * that runs `kelta mcp serve --profile <p>`, from the catalog. Security path: it writes a command
 * line into another program's configuration and runs that program's own registration command.
 *
 * - `--admin` (kn-dev spec p8/41 R29): the entry runs `serve` with `--admin`, and its default name
 *   ends in `-admin`, so it sits beside the user address's entry.
 * - The entry names a profile and never holds a token, a base URL or any other variable: `{env}`
 *   is `KN_CONFIG_DIR` and `KN_CREDENTIAL_STORE` when they are set here, else nothing.
 * - A `--name` outside `[A-Za-z0-9][A-Za-z0-9._-]{0,63}` (so no leading `-` or `.`) and an
 *   unknown client are refused before anything is read, written or run.
 * - `file`: a symbolic link, or a file that is not one JSON object, is `CLIENT_CONFIG_INVALID` and
 *   the entry is printed; a differing entry of the name is replaced only after consent; every
 *   other key keeps its value and order; the write is a new file in the same directory and a
 *   rename, keeping the file's mode.
 * - `command`: run without a shell, with a 30 s deadline, with this environment minus
 *   `KN_API_TOKEN` and `KN_BASE_URL`; `--yes` runs `remove` first.
 * - Before writing or running, one `initialize` through the entry's kn-mcp endpoint (`--no-check` skips it).
 */
import { randomBytes } from 'node:crypto';
import {
  chmodSync,
  closeSync,
  constants,
  fchmodSync,
  fsyncSync,
  lstatSync,
  mkdirSync,
  openSync,
  readFileSync,
  realpathSync,
  renameSync,
  type Stats,
  unlinkSync,
  writeSync,
} from 'node:fs';
import path from 'node:path';
import { isDeepStrictEqual } from 'node:util';

import type { BuildInfo } from '../../build.ts';
import { type CommandDefinition, type Context, confirm, type Result, stringOption } from '../../command.ts';
import { profileOrFail, resolveConnection, select } from '../../config/resolve.ts';
import { loadConfig } from '../../config/store.ts';
import { CliError } from '../../errors.ts';
import { failureOf } from '../../http/api.ts';
import { LostAnswer } from '../../http/fetch.ts';
import { type McpAddress, sendModule } from '../../http/module.ts';
import type { Runtime } from '../../runtime.ts';
import {
  CATALOG,
  clientOf,
  type McpClient,
  type OsKey,
  pointerSegments,
  renderArgv,
  renderStdioEntry,
  type StdioValues,
} from './catalog.ts';
import { addressOf, initializeBody, notInstalled } from './protocol.ts';

/** Terms → server name. */
export const SERVER_NAME = /^[A-Za-z0-9][A-Za-z0-9._-]{0,63}$/;
export const CHILD_TIMEOUT_MS = 30_000;
const CHECK_TIMEOUT_MS = 30_000;
/** The variables the launched proxy needs to find the same profile and store. */
const PASSED_ENV = ['KN_CONFIG_DIR', 'KN_CREDENTIAL_STORE'] as const;
/** Never passed to a client's command (spec p5/19 C15's child rule). */
const CHILD_DROPPED_ENV = new Set(['KN_API_TOKEN', 'KN_BASE_URL']);

/** A compiled binary (its build defined a commit) runs itself by absolute path; a source run, `kelta`. */
export function commandOf(rt: Pick<Runtime, 'process'>, build: BuildInfo): { command: string; compiled: boolean } {
  if (build.commit === 'unknown') return { command: 'kelta', compiled: false };
  let file = rt.process.execPath;
  try {
    file = realpathSync(file);
  } catch {
    // keep the path as the process reports it
  }
  return { command: path.resolve(file), compiled: true };
}

export function stdioValues(
  rt: Pick<Runtime, 'env' | 'process'>,
  build: BuildInfo,
  profile: string,
  address: McpAddress,
): StdioValues {
  const env: Record<string, string> = {};
  for (const name of PASSED_ENV) {
    const value = rt.env[name];
    if (value !== undefined && value !== '') env[name] = value;
  }
  const args = ['mcp', 'serve', '--profile', profile, ...(address === 'admin' ? ['--admin'] : [])];
  return { command: commandOf(rt, build).command, args, env };
}

/** The profile `install` points at: `--profile`, `KN_PROFILE` or the default; never the environment. */
function profileName(ctx: Context): string {
  const config = loadConfig(ctx.rt);
  const selection = select(ctx.rt.env, config, ctx.profile);
  if (selection.kind === 'environment') {
    throw new CliError(
      'PROFILE_REQUIRED',
      'KN_BASE_URL and KN_API_TOKEN name no stored profile for the client to run; sign in with kelta auth login and pass --profile',
    );
  }
  if (selection.kind === 'none') throw new CliError('AUTH_REQUIRED', selection.reason);
  profileOrFail(config, selection.name);
  return selection.name;
}

/** C13: one `initialize` through the endpoint with the profile's session. */
async function checkEndpoint(ctx: Context, address: McpAddress): Promise<void> {
  const connection = resolveConnection(ctx.rt, ctx.verbose, ctx.profile);
  let answer: Awaited<ReturnType<typeof sendModule>>;
  try {
    answer = await sendModule(ctx.rt, connection, ctx.verbose, {
      address,
      body: initializeBody(1),
      timeoutMs: CHECK_TIMEOUT_MS,
    });
  } catch (error) {
    if (error instanceof LostAnswer) throw new CliError('NETWORK_ERROR', `${connection.base.origin}: ${error.message}`);
    throw error;
  }
  if (answer.status === 200) return;
  if (answer.status === 404) {
    throw new CliError('MCP_NOT_INSTALLED', notInstalled(address), {
      hint: `an administrator installs ${address === 'admin' ? 'or upgrades ' : ''}kn-mcp on this tenant`,
    });
  }
  if (answer.status === 401) {
    throw new CliError(
      'TOKEN_INVALID',
      `kn-mcp refused the profile's session; kelta auth login --profile ${connection.profileName ?? ''}`,
    );
  }
  throw failureOf(answer);
}

function osKey(platform: string): OsKey | null {
  return platform === 'darwin' || platform === 'linux' || platform === 'win32' ? platform : null;
}

function invalid(file: string, why: string, entryDocument: string): CliError {
  return new CliError(
    'CLIENT_CONFIG_INVALID',
    `${file} ${why}; nothing was written. Merge this entry yourself:\n${entryDocument}`,
  );
}

/** Creates the missing directories of `dir`, each `0700`. */
function ensureDir(dir: string): void {
  const missing: string[] = [];
  let current = dir;
  for (;;) {
    try {
      lstatSync(current);
      break;
    } catch {
      missing.unshift(current);
      const parent = path.dirname(current);
      if (parent === current) break;
      current = parent;
    }
  }
  for (const created of missing) {
    mkdirSync(created, { mode: 0o700 });
    chmodSync(created, 0o700);
  }
}

/** Writes `file` through a new exclusive file in its directory and a rename, with `mode`. */
export function replaceFileContent(file: string, content: string, mode: number): void {
  const dir = path.dirname(file);
  const temporary = path.join(dir, `.${path.basename(file)}.${randomBytes(8).toString('hex')}.tmp`);
  const fd = openSync(
    temporary,
    constants.O_WRONLY | constants.O_CREAT | constants.O_EXCL | constants.O_NOFOLLOW,
    0o600,
  );
  try {
    try {
      fchmodSync(fd, mode);
      const bytes = Buffer.from(content, 'utf-8');
      let written = 0;
      while (written < bytes.length) written += writeSync(fd, bytes, written);
      fsyncSync(fd);
    } finally {
      closeSync(fd);
    }
    renameSync(temporary, file);
  } catch (error) {
    try {
      unlinkSync(temporary);
    } catch {
      // renamed or never created
    }
    throw error;
  }
}

function isObject(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

interface Outcome {
  client: string;
  name: string;
  written: string | null;
  ran: string[] | null;
  changed: boolean;
}

function resultOf(outcome: Outcome, text: string): Result {
  return { data: outcome, text };
}

async function installFile(
  ctx: Context,
  client: McpClient & { stdio: { kind: 'file' } },
  name: string,
  entry: Record<string, unknown>,
  yes: boolean,
): Promise<Result> {
  const { rt } = ctx;
  const os = osKey(rt.process.platform);
  const relative = os === null ? undefined : client.stdio.paths[os];
  if (relative === undefined) {
    throw new CliError('CLIENT_NOT_ON_THIS_OS', `${client.title} has no configuration file on ${rt.process.platform}`);
  }
  const file =
    client.stdio.scope === 'user'
      ? path.join(rt.process.homedir(), relative.replace(/^~\//, ''))
      : path.resolve(rt.process.cwd(), relative);
  const segments = pointerSegments(client.stdio.pointer);
  const entryDocument = JSON.stringify({ [name]: entry }, null, 2);
  let stats: Stats | null = null;
  try {
    stats = lstatSync(file);
  } catch {
    stats = null;
  }
  let document: Record<string, unknown> = {};
  if (stats !== null) {
    if (stats.isSymbolicLink()) throw invalid(file, 'is a symbolic link', entryDocument);
    if (!stats.isFile()) throw invalid(file, 'is not a file', entryDocument);
    let parsed: unknown;
    try {
      parsed = JSON.parse(readFileSync(file, 'utf-8'));
    } catch {
      throw invalid(file, 'is not JSON (comments are not read)', entryDocument);
    }
    if (!isObject(parsed)) throw invalid(file, 'is not one JSON object', entryDocument);
    document = parsed;
  }
  let servers: Record<string, unknown> = document;
  for (const segment of segments) {
    const next = servers[segment];
    if (next === undefined) {
      const created: Record<string, unknown> = {};
      servers[segment] = created;
      servers = created;
    } else if (isObject(next)) servers = next;
    else throw invalid(file, `holds no object at ${client.stdio.pointer}`, entryDocument);
  }
  const existing = servers[name];
  const outcome = { client: client.id, name, written: file, ran: null };
  if (existing !== undefined && isDeepStrictEqual(existing, entry)) {
    return resultOf({ ...outcome, changed: false }, `${name} is already installed in ${file}`);
  }
  if (existing !== undefined) await confirm(ctx, yes, `Replace the entry ${name} in ${file}?`);
  servers[name] = entry;
  if (stats === null) ensureDir(path.dirname(file));
  replaceFileContent(file, `${JSON.stringify(document, null, 2)}\n`, stats === null ? 0o600 : stats.mode & 0o777);
  return resultOf({ ...outcome, changed: true }, `installed ${name} in ${file}`);
}

async function installCommand(
  ctx: Context,
  client: McpClient & { stdio: { kind: 'command' } },
  name: string,
  entry: Record<string, unknown>,
  yes: boolean,
): Promise<Result> {
  const { rt } = ctx;
  const values = { name, entry: JSON.stringify(entry) };
  const add = renderArgv(client.stdio.add, values);
  const env: Record<string, string> = {};
  for (const [key, value] of Object.entries(rt.env)) {
    if (value !== undefined && !CHILD_DROPPED_ENV.has(key)) env[key] = value;
  }
  const [program, ...args] = add as [string, ...string[]];
  if (yes && client.stdio.remove !== undefined) {
    const [removeProgram, ...removeArgs] = renderArgv(client.stdio.remove, values) as [string, ...string[]];
    await rt.process.run(removeProgram, removeArgs, { env, timeoutMs: CHILD_TIMEOUT_MS });
  }
  const outcome = await rt.process.run(program, args, { env, timeoutMs: CHILD_TIMEOUT_MS });
  const line = JSON.stringify(add);
  switch (outcome.kind) {
    case 'not-found':
      throw new CliError('CLIENT_NOT_FOUND', `${program} is not on PATH; run it yourself: ${line}`);
    case 'timeout':
      throw new CliError(
        'CLIENT_COMMAND_FAILED',
        `${program} did not finish within ${CHILD_TIMEOUT_MS / 1000} s: ${line}`,
      );
    case 'exited':
      if (outcome.code !== 0) {
        throw new CliError(
          'CLIENT_COMMAND_FAILED',
          `${program} exited ${outcome.code}: ${outcome.stderr.trim() || '(no output)'}`,
          yes ? {} : { hint: 'pass --yes to replace an entry of that name' },
        );
      }
      return resultOf(
        { client: client.id, name, written: null, ran: add, changed: true },
        `installed ${name} with ${program}`,
      );
  }
}

export const mcpInstall: CommandDefinition = {
  group: 'mcp',
  name: 'install',
  summary: "Write an MCP client's entry that runs kelta mcp serve for a profile (no token in it)",
  arguments: [{ name: 'client', description: CATALOG.clients.map((c) => c.id).join(', '), required: true }],
  options: [
    { flags: '--admin', description: "use kn-mcp's admin address: the tools that change the workspace's setup" },
    {
      flags: '--name <name>',
      description: 'the server name in the client (default kn-<profile>, with --admin kn-<profile>-admin)',
    },
    { flags: '--print', description: 'print the entry or the command; write and run nothing' },
    { flags: '--no-check', description: 'do not check kn-mcp answers first' },
    { flags: '--yes', description: 'replace an entry of the same name without asking' },
  ],
  dangerous: true,
  requiresSession: true,
  examples: [
    { command: 'kelta mcp install cursor', description: "add the active profile's server to Cursor" },
    {
      command: 'kelta mcp install claude-code --profile <profile>',
      description: 'register a profile with Claude Code',
    },
    {
      command: 'kelta mcp install claude-code --admin',
      description: 'register the admin address beside the first entry',
    },
    { command: 'kelta mcp install vscode --yes', description: "replace the project's VS Code entry" },
    { command: 'kelta mcp install generic --print', description: 'print the entry for any stdio client' },
  ],
  // Consent depends on what the client's file holds, not on the line.
  asks: () => false,
  async run(ctx, args, options) {
    const id = args[0] as string;
    const given = stringOption(options, 'name');
    if (given !== undefined && !SERVER_NAME.test(given)) {
      throw new CliError('INVALID_ARGUMENTS', '--name is 1-64 of A-Z a-z 0-9 . _ -, starting with a letter or digit');
    }
    const client = clientOf(id);
    if (client === undefined) {
      throw new CliError(
        'INVALID_ARGUMENTS',
        `no client '${id}'; one of ${CATALOG.clients.map((c) => c.id).join(', ')}`,
      );
    }
    const profile = profileName(ctx);
    const address = addressOf(options);
    const name = given ?? `kn-${profile}${address === 'admin' ? '-admin' : ''}`;
    if (!SERVER_NAME.test(name)) throw new CliError('INVALID_ARGUMENTS', `${name} is not a server name; pass --name`);
    const values = stdioValues(ctx.rt, ctx.build, profile, address);
    const entry = renderStdioEntry(client.stdio.entry, values);
    if (!commandOf(ctx.rt, ctx.build).compiled) {
      ctx.rt.io.err('note: this is not a compiled build; the entry runs `kelta` from PATH\n');
    }
    if (client.stdio.kind === 'file' && osKey(ctx.rt.process.platform) !== null) {
      if (client.stdio.paths[osKey(ctx.rt.process.platform) as OsKey] === undefined) {
        throw new CliError(
          'CLIENT_NOT_ON_THIS_OS',
          `${client.title} has no configuration file on ${ctx.rt.process.platform}`,
        );
      }
    }
    const printOnly = options.print === true || client.stdio.kind === 'print';
    if (printOnly) {
      const printed =
        client.stdio.kind === 'command' ? renderArgv(client.stdio.add, { name, entry: JSON.stringify(entry) }) : entry;
      if (ctx.output === 'json') {
        return {
          data: { client: client.id, name, written: null, ran: null, changed: false, printed },
          text: null,
        };
      }
      return { data: null, text: JSON.stringify(printed, null, 2) };
    }
    if (options.check !== false) await checkEndpoint(ctx, address);
    const yes = options.yes === true;
    if (client.stdio.kind === 'file') {
      return installFile(ctx, client as McpClient & { stdio: { kind: 'file' } }, name, entry, yes);
    }
    return installCommand(ctx, client as McpClient & { stdio: { kind: 'command' } }, name, entry, yes);
  },
};
