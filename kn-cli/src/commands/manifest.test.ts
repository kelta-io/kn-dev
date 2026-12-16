import { readFileSync, writeFileSync } from 'node:fs';
import path from 'node:path';

import Ajv2020 from 'ajv/dist/2020.js';
import { describe, expect, it } from 'vitest';

import { COMMANDS } from '../cli.ts';
import { commandName } from '../command.ts';
import { parseLine } from '../testing/argv.ts';
import { FakePlatform, fakeRuntime, RELEASE } from '../testing/fakes.ts';
import { browserLogin, cli } from '../testing/seed.ts';
import type { CommandManifest } from './manifest.ts';

const SCHEMA = JSON.parse(
  readFileSync(new URL('../../../kn-protocol/schemas/cli/command-manifest.v1.schema.json', import.meta.url), 'utf-8'),
) as object;

async function manifestOf(argv: string[] = ['manifest']): Promise<CommandManifest> {
  const rt = fakeRuntime();
  expect(await cli(rt, argv)).toBe(0);
  return JSON.parse(rt.captured.out) as CommandManifest;
}

/** Every example of a definition, its verbs' included. */
function examplesOf(definition: (typeof COMMANDS)[number]): string[] {
  return [...definition.examples, ...(definition.verbs ?? []).flatMap((v) => v.examples)].map((e) => e.command);
}

describe('kelta manifest (kn-dev spec p5/22 C1)', () => {
  it('the document matches command-manifest.v1', async () => {
    const validate = new Ajv2020({ strict: true, allErrors: true }).compile(SCHEMA);
    const document = await manifestOf();
    expect(validate(document), JSON.stringify(validate.errors)).toBe(true);
    expect(document.cli).toEqual({ version: RELEASE.version, commit: RELEASE.commit, target: RELEASE.target });
    expect(document.exitCodes).toEqual({ ok: 0, failure: 1, usage: 2, auth: 3, notFound: 4, conflict: 5 });
    expect(document.errorShape.codes.PROFILE_REQUIRED).toBe(2);
    expect(document.globalOptions.map((o) => o.name)).toEqual(['--profile', '--output', '--verbose', '--version']);
  });

  it('one entry per definition in COMMANDS order', async () => {
    const document = await manifestOf();
    expect(document.commands.map((c) => c.command)).toEqual(COMMANDS.map(commandName));
    const api = document.commands.find((c) => c.command === 'kelta api');
    expect(api?.options.find((o) => o.name === '--header')).toMatchObject({ takesValue: true, repeat: true });
    expect(api?.options.find((o) => o.name === '--yes')).toMatchObject({ takesValue: false, repeat: false });
  });

  it('no request and no config read', async () => {
    const rt = fakeRuntime();
    // A config file that cannot be read: the manifest never opens it.
    writeFileSync(path.join(path.dirname(rt.dir), 'not-a-dir'), '');
    rt.env = { ...rt.env, KN_CONFIG_DIR: path.join(path.dirname(rt.dir), 'not-a-dir') };
    expect(await cli(rt, ['manifest'])).toBe(0);
    expect(rt.requests).toEqual([]);
    expect(rt.captured.err).toBe('');
  });

  it('no passive check after manifest, docs or mcp serve', async () => {
    const platform = new FakePlatform();
    const rt = fakeRuntime({ handler: platform.handler, env: { KN_CREDENTIAL_STORE: 'file' } });
    expect(await browserLogin(rt)).toBe(0);
    rt.tty.stderr = true;
    for (const argv of [['manifest'], ['docs'], ['mcp', 'serve']]) {
      rt.requests.length = 0;
      expect(await cli(rt, argv)).toBe(0);
      expect(rt.requests.map((r) => new URL(r.url).pathname)).not.toContain('/cli/manifest.json');
    }
    // The check still runs after another command.
    rt.requests.length = 0;
    await cli(rt, ['profile', 'list']);
    expect(rt.requests.map((r) => new URL(r.url).pathname)).toContain('/cli/manifest.json');
  });

  it('--group', async () => {
    const mcp = await manifestOf(['manifest', '--group', 'mcp']);
    expect(mcp.commands.map((c) => c.command)).toEqual(['kelta mcp serve', 'kelta mcp install']);
    const top = await manifestOf(['manifest', '--group', '']);
    expect(top.commands.every((c) => c.group === null)).toBe(true);
    expect(top.commands.map((c) => c.command)).toContain('kelta api');
    const rt = fakeRuntime();
    expect(await cli(rt, ['manifest', '--group', 'nope'])).toBe(2);
    const error = (JSON.parse(rt.captured.err) as { errors: Array<{ code: string; detail: string }> }).errors[0];
    expect(error?.code).toBe('INVALID_ARGUMENTS');
    expect(error?.detail).toContain('mcp');
  });

  it('json whatever --output', async () => {
    const text = await manifestOf(['manifest', '--output', 'text']);
    expect(text.manifestVersion).toBe(1);
    const json = await manifestOf(['manifest', '--output', 'json']);
    expect(json).toEqual(text);
  });
});

describe('examples (kn-dev spec p5/22 C2, C3)', () => {
  it('every definition has an example', () => {
    for (const definition of COMMANDS) {
      expect(definition.examples.length, commandName(definition)).toBeGreaterThan(0);
      for (const verb of definition.verbs ?? []) expect(verb.examples.length, verb.command).toBeGreaterThan(0);
      for (const example of [...definition.examples, ...(definition.verbs ?? []).flatMap((v) => v.examples)]) {
        expect(example.command.startsWith('kelta '), example.command).toBe(true);
        expect(/[\r\n]/.test(example.command), example.command).toBe(false);
        expect(example.description.length, example.command).toBeGreaterThan(0);
      }
    }
  });

  it('every example parses to its own command', async () => {
    for (const definition of COMMANDS) {
      for (const line of examplesOf(definition)) {
        const parsed = await parseLine(line);
        expect(parsed, `${line} parses`).not.toBeNull();
        expect(parsed?.definition, line).toBe(definition);
      }
      for (const verb of definition.verbs ?? []) {
        for (const example of verb.examples) {
          const parsed = await parseLine(example.command);
          // A passthrough verb is the first argument (records) or the second (config <type>).
          expect(parsed?.args.slice(0, 2), example.command).toContain(verb.verb);
        }
      }
    }
  });

  it('an example that would ask carries --yes', async () => {
    let asking = 0;
    for (const definition of COMMANDS) {
      for (const line of examplesOf(definition)) {
        const parsed = await parseLine(line);
        if (parsed === null) throw new Error(`${line} does not parse`);
        const asks = definition.asks?.(parsed.args, parsed.options) ?? definition.dangerous;
        const yes = parsed.options.yes === true || parsed.args.includes('--yes');
        if (asks) asking += 1;
        expect(!asks || yes, `${line} would ask: add --yes`).toBe(true);
      }
    }
    expect(asking).toBeGreaterThan(5);
    // `kelta api GET` asks for nothing.
    const get = await parseLine('kelta api GET /api/me');
    expect(get?.definition.asks?.(get.args, get.options)).toBe(false);
  });

  it('passthrough verbs are listed', async () => {
    const document = await manifestOf();
    const verbs = (name: string) =>
      (document.commands.find((c) => c.command === name)?.verbs ?? []).map((v) => v.command);
    expect(verbs('kelta config')).toEqual([
      'kelta config <type> list',
      'kelta config <type> get',
      'kelta config <type> schema',
      'kelta config <type> apply',
      'kelta config <type> delete',
      'kelta config seed',
    ]);
    expect(verbs('kelta records')).toEqual([
      'kelta records list',
      'kelta records get',
      'kelta records create',
      'kelta records update',
      'kelta records delete',
      'kelta records search',
    ]);
    const apply = document.commands.find((c) => c.command === 'kelta config')?.verbs?.find((v) => v.verb === 'apply');
    expect(apply?.flagsFrom).toBe('kelta config <type> schema');
    expect(apply?.options.find((o) => o.name === '--file')).toMatchObject({ repeat: true, takesValue: true });
    const create = document.commands
      .find((c) => c.command === 'kelta records')
      ?.verbs?.find((v) => v.verb === 'create');
    expect(create?.flagsFrom).toBe('kelta records create <collection> --help');
    expect(create?.arguments.map((a) => a.name)).toEqual(['collection']);
  });
});
