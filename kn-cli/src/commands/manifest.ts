/**
 * `kelta manifest [--group <g>]` (kn-dev spec p5/22 C1–C3): every command as one JSON document
 * (kn-protocol `schemas/cli/command-manifest.v1.schema.json`), generated from the command
 * definitions at run time. It needs no session, sends no request and reads no config, so an agent
 * runs it before `auth login`; it is the same for every tenant and caller. Always JSON.
 */
import type { BuildInfo } from '../build.ts';
import {
  type ArgumentDefinition,
  type CommandDefinition,
  commandName,
  type Example,
  GLOBAL_OPTIONS,
  type OptionDefinition,
  PRINTED,
  stringOption,
  type VerbDefinition,
} from '../command.ts';
import { CLI_ERRORS, CliError, EXIT } from '../errors.ts';

export const MANIFEST_VERSION = 1;

/** kn-cli's README → Environment, one line each. */
export const ENVIRONMENT: ReadonlyArray<{ name: string; description: string }> = [
  { name: 'KN_PROFILE', description: 'The active profile' },
  {
    name: 'KN_BASE_URL',
    description:
      'With KN_API_TOKEN: a connection with a personal access token and nothing stored; one alone is refused',
  },
  { name: 'KN_API_TOKEN', description: 'The personal access token of a KN_BASE_URL connection' },
  { name: 'KN_CONFIG_DIR', description: 'The config directory' },
  { name: 'KN_CREDENTIAL_STORE', description: 'auto, keychain or file' },
  {
    name: 'KN_CLI_REFRESH_SKEW_SECONDS',
    description: 'Refresh this many seconds before the access token expires (default 60, 0-3600)',
  },
  { name: 'KN_UPDATE_CHECK', description: '0 turns the daily update notice off' },
  { name: 'KN_INSTALL_DIR', description: 'Where install.sh installs kelta' },
];

export interface ManifestOption {
  flags: string;
  name: string;
  takesValue: boolean;
  repeat: boolean;
  description: string;
}

export interface ManifestVerb {
  command: string;
  verb: string;
  summary: string;
  arguments: ArgumentDefinition[];
  options: ManifestOption[];
  examples: Example[];
  flagsFrom: string | null;
}

export interface ManifestCommand {
  command: string;
  group: string | null;
  name: string;
  summary: string;
  arguments: ArgumentDefinition[];
  options: ManifestOption[];
  dangerous: boolean;
  requiresSession: boolean;
  passthrough: boolean;
  examples: Example[];
  verbs?: ManifestVerb[];
}

export interface CommandManifest {
  manifestVersion: 1;
  cli: { version: string; commit: string; target: string };
  globalOptions: ManifestOption[];
  exitCodes: Record<string, number>;
  errorShape: { description: string; codes: Record<string, number> };
  environment: Array<{ name: string; description: string }>;
  commands: ManifestCommand[];
}

/** The long flag of commander flags (`-f, --file <path>` → `--file`). */
export function longFlag(flags: string): string {
  const match = /--[a-z][a-z0-9-]*/.exec(flags);
  if (match === null) throw new Error(`no long flag in ${flags}`);
  return match[0];
}

export function optionOf(option: OptionDefinition): ManifestOption {
  return {
    flags: option.flags,
    name: longFlag(option.flags),
    takesValue: /[<[]/.test(option.flags),
    repeat: option.repeat === true,
    description: option.description,
  };
}

function verbOf(verb: VerbDefinition): ManifestVerb {
  return {
    command: verb.command,
    verb: verb.verb,
    summary: verb.summary,
    arguments: verb.arguments.map((a) => ({ ...a })),
    options: verb.options.map(optionOf),
    examples: verb.examples.map((e) => ({ ...e })),
    flagsFrom: verb.flagsFrom,
  };
}

export function commandOf(definition: CommandDefinition): ManifestCommand {
  return {
    command: commandName(definition),
    group: definition.group,
    name: definition.name,
    summary: definition.summary,
    arguments: definition.arguments.map((a) => ({ ...a })),
    options: definition.options.map(optionOf),
    dangerous: definition.dangerous,
    requiresSession: definition.requiresSession,
    passthrough: definition.passthrough === true,
    examples: definition.examples.map((e) => ({ ...e })),
    ...(definition.verbs === undefined ? {} : { verbs: definition.verbs.map(verbOf) }),
  };
}

export function buildManifest(commands: readonly CommandDefinition[], build: BuildInfo): CommandManifest {
  return {
    manifestVersion: MANIFEST_VERSION,
    cli: { version: build.version, commit: build.commit, target: build.target },
    globalOptions: GLOBAL_OPTIONS.map(optionOf),
    exitCodes: { ...EXIT },
    errorShape: {
      description:
        'A failure prints one JSON:API error document on stderr ({"errors":[…]}) with --output json or when stderr is not a terminal, else "error: <code>: <detail>". An API failure carries the server\'s error objects; a CLI failure is one object with code, title, detail and meta.exitCode.',
      codes: Object.fromEntries(Object.entries(CLI_ERRORS).map(([code, { exit }]) => [code, exit])),
    },
    environment: ENVIRONMENT.map((e) => ({ ...e })),
    commands: commands.map(commandOf),
  };
}

/** The groups a `--group` may name: `""` for the top-level commands. */
export function groupsOf(commands: readonly CommandDefinition[]): string[] {
  return [...new Set(commands.map((c) => c.group ?? ''))];
}

export const manifest: CommandDefinition = {
  group: null,
  name: 'manifest',
  summary: 'Print every command as one JSON document (arguments, options, consent, examples, exit codes)',
  arguments: [],
  options: [{ flags: '--group <group>', description: 'only the commands of one group ("" for the top-level ones)' }],
  dangerous: false,
  requiresSession: false,
  examples: [
    { command: 'kelta manifest', description: 'every command, before signing in' },
    { command: 'kelta manifest --group mcp', description: 'the commands of one group' },
  ],
  async run(ctx, _args, options) {
    const document = buildManifest(ctx.commands, ctx.build);
    const group = stringOption(options, 'group');
    if (group !== undefined) {
      const groups = groupsOf(ctx.commands);
      if (!groups.includes(group)) {
        const named = groups.map((g) => (g === '' ? '"" (top level)' : g)).join(', ');
        throw new CliError('INVALID_ARGUMENTS', `no group '${group}'; the groups are ${named}`);
      }
      document.commands = document.commands.filter((c) => (c.group ?? '') === group);
    }
    ctx.rt.io.out(`${JSON.stringify(document, null, 2)}\n`);
    return PRINTED;
  },
};
