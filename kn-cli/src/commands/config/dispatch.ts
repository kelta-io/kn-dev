/**
 * `kelta config [<type> <verb> …]` (kn-dev spec p5/20 C10, C11): the types list is read on every
 * run, so the commands are the tenant's types. No argument lists the types; `<type> <verb>` runs
 * a verb: `list`, `get`, `schema` for every type, `apply` and `delete` unless the type is
 * `readOnly`. Each verb's arguments are parsed with a commander command of its own, which for
 * `apply` carries the flags generated from the type's schema (C12).
 */
import { Command, Option } from 'commander';

import type { Connection } from '../../auth/session.ts';
import type { Context, Result } from '../../command.ts';
import { resolveConnection } from '../../config/resolve.ts';
import { CliError } from '../../errors.ts';
import { runApply } from './apply.ts';
import { runDelete } from './delete.ts';
import { type Edits, flagsOf, type GeneratedFlag, parseFlag } from './flags.ts';
import { runGet, runSchema } from './get.ts';
import { runList } from './list.ts';
import { refuseUnconfirmable } from './plan.ts';
import { runSeedPull } from './seed.ts';
import { type ConfigType, readSchema, readTypes, typesResult } from './types.ts';

export const READ_VERBS = ['list', 'get', 'schema'] as const;
export const WRITE_VERBS = ['apply', 'delete'] as const;
export type Verb = (typeof READ_VERBS)[number] | (typeof WRITE_VERBS)[number];

export const VERB_SUMMARIES: Record<Verb, string> = {
  list: 'list the items (--provenance, --in-tree, --prefix)',
  get: 'print one item form',
  schema: "print the type's schema",
  apply: 'plan and apply items from -f files or flags',
  delete: 'plan and apply the deletion of items',
};

export function verbsOf(type: ConfigType | null): Verb[] {
  return type?.readOnly === true ? [...READ_VERBS] : [...READ_VERBS, ...WRITE_VERBS];
}

function isHelp(arg: string | undefined): boolean {
  return arg === '--help' || arg === '-h';
}

function verbLines(verbs: readonly Verb[]): string {
  return verbs.map((verb) => `  ${verb.padEnd(8)}${VERB_SUMMARIES[verb]}`).join('\n');
}

const USAGE = 'Usage: kelta config [<type> <verb> [arguments]]';

/** C11: the verbs, and the types when a session answers. */
async function help(ctx: Context): Promise<Result> {
  let connection: Connection;
  try {
    connection = resolveConnection(ctx.rt, ctx.verbose, ctx.profile);
  } catch (error) {
    if (!(error instanceof CliError) || error.code !== 'AUTH_REQUIRED') throw error;
    const text = `${USAGE}\n\nVerbs:\n${verbLines(verbsOf(null))}\n\nListing the types needs a session: kelta auth login --base-url <origin>/<slug>`;
    return { data: { verbs: verbsOf(null), types: null }, text };
  }
  const types = await readTypes(ctx, connection);
  const listed = typesResult(types);
  return {
    data: { verbs: verbsOf(null), types: listed.data },
    text: `${USAGE}\n\nVerbs:\n${verbLines(verbsOf(null))}\n\nTypes:\n${listed.text}`,
  };
}

function typeOrFail(types: readonly ConfigType[], name: string): ConfigType {
  const type = types.find((t) => t.name === name);
  if (type === undefined) {
    throw new CliError('UNKNOWN_CONFIG_TYPE', `the tenant has no config type '${name}'; kelta config lists them`);
  }
  return type;
}

function collect(value: string, previous: string[] | undefined): string[] {
  return [...(previous ?? []), value];
}

/** One verb's commander command; help and parse errors go where the program's go. */
function verbCommand(ctx: Context, type: ConfigType, verb: Verb): Command {
  return new Command(`kelta config ${type.name} ${verb}`)
    .description(VERB_SUMMARIES[verb])
    .exitOverride()
    .configureOutput({
      writeOut: (text) => ctx.rt.io.out(text),
      writeErr: (text) => ctx.rt.io.err(text),
      outputError: () => {},
    })
    .showSuggestionAfterError(false)
    .action(() => {});
}

/**
 * A verb's static arguments and options: the ones every type has. `apply` adds the flags of the
 * type's schema after them. The command manifest lists these (kn-dev spec p5/22 C3).
 */
export function staticOptions(command: Command, verb: Verb): Command {
  switch (verb) {
    case 'list':
      return command
        .option('--provenance <value>', 'only items of this provenance')
        .option('--in-tree <bool>', 'only items in (true) or out of (false) the tree')
        .option('--prefix <text>', 'only keys that start with it');
    case 'get':
      return command.argument('<key>', 'the natural key');
    case 'schema':
      return command;
    case 'apply':
      return writeOptions(
        command
          .argument('[key]', 'the natural key of the item to edit')
          .option('-f, --file <path>', 'a JSON item form or array of them; - for standard input (repeats)', collect)
          .option('--unset <property>', 'remove a top-level property (repeats)', collect)
          .option('--allow-destructive', 'apply a plan with destructive steps'),
      );
    case 'delete':
      return writeOptions(command.argument('<keys...>', 'the natural keys of the items to delete'));
  }
}

function writeOptions(command: Command): Command {
  return command
    .option('--yes', 'do not ask before applying')
    .option('--dry-run', 'plan and print, apply nothing')
    .option('--show-values', "print each change's values")
    .option('--environment <name>', "the environment whose overlay holds this tenant's values");
}

interface Parsed {
  args: string[];
  options: Record<string, unknown>;
}

function parse(command: Command, rest: readonly string[]): Parsed {
  command.parse([...rest], { from: 'user' });
  return {
    args: (command.processedArgs as unknown[]).flat().filter((v): v is string => typeof v === 'string'),
    options: command.opts(),
  };
}

function flagOptions(command: Command, flags: readonly GeneratedFlag[]): Map<string, GeneratedFlag> {
  const byAttribute = new Map<string, GeneratedFlag>();
  for (const flag of flags) {
    const option = new Option(
      `${flag.flag} <value>`,
      `set ${flag.property} (${flag.values === null ? flag.type : flag.values.map((v) => JSON.stringify(v)).join('|')})`,
    );
    command.addOption(option);
    byAttribute.set(option.attributeName(), flag);
  }
  return byAttribute;
}

function stringOf(options: Record<string, unknown>, name: string): string | undefined {
  const value = options[name];
  return typeof value === 'string' ? value : undefined;
}

function listOf(options: Record<string, unknown>, name: string): string[] {
  const value = options[name];
  return Array.isArray(value) ? value.filter((v): v is string => typeof v === 'string') : [];
}

async function runVerb(
  ctx: Context,
  connection: Connection,
  type: ConfigType,
  verb: Verb,
  rest: readonly string[],
): Promise<Result> {
  const command = staticOptions(verbCommand(ctx, type, verb), verb);
  switch (verb) {
    case 'list': {
      const { options } = parse(command, rest);
      const filters = {
        ...(stringOf(options, 'provenance') === undefined
          ? {}
          : { provenance: stringOf(options, 'provenance') as string }),
        ...(stringOf(options, 'inTree') === undefined ? {} : { inTree: stringOf(options, 'inTree') as string }),
        ...(stringOf(options, 'prefix') === undefined ? {} : { prefix: stringOf(options, 'prefix') as string }),
      };
      return runList(ctx, connection, type, filters);
    }
    case 'get': {
      const { args } = parse(command, rest);
      return runGet(ctx, connection, type, args[0] as string);
    }
    case 'schema':
      parse(command, rest);
      return runSchema(ctx, connection, type);
    case 'apply': {
      const generated = flagOptions(command, flagsOf(await readSchema(ctx, connection, type)));
      const { args, options } = parse(command, rest);
      const set = new Map<string, unknown>();
      for (const [attribute, flag] of generated) {
        const raw = stringOf(options, attribute);
        if (raw !== undefined) set.set(flag.property, parseFlag(flag, raw));
      }
      const edits: Edits = { set, unset: listOf(options, 'unset') };
      return runApply(ctx, connection, type, {
        key: args[0],
        files: listOf(options, 'file'),
        edits,
        environment: stringOf(options, 'environment'),
        yes: options.yes === true,
        dryRun: options.dryRun === true,
        allowDestructive: options.allowDestructive === true,
        showValues: options.showValues === true,
      });
    }
    case 'delete': {
      const { args, options } = parse(command, rest);
      return runDelete(ctx, connection, type, {
        keys: args,
        environment: stringOf(options, 'environment'),
        yes: options.yes === true,
        dryRun: options.dryRun === true,
        showValues: options.showValues === true,
      });
    }
  }
}

/** `kelta config seed pull <collection>` (kn-dev spec p10/11 R8): the options, for the manifest too. */
export function seedPullOptions(command: Command): Command {
  return command
    .argument('<collection>', 'the collection to export: field-definition-sets')
    .option('--filter <name=value>', 'only rows whose attribute has the value (repeats)', collect)
    .option('--out <dir>', 'the directory that gets seed/<collection>/k~<key>.json (default .)', '.');
}

async function seedCommand(ctx: Context, rest: readonly string[]): Promise<Result> {
  const [verb, ...more] = rest;
  if (verb === undefined || isHelp(verb)) {
    return {
      data: { verbs: ['pull'] },
      text: 'Usage: kelta config seed pull <collection> [--filter <name=value>] [--out <dir>]',
    };
  }
  if (verb !== 'pull') throw new CliError('INVALID_ARGUMENTS', `'${verb}' is not a seed verb; pull`);
  const command = seedPullOptions(
    new Command('kelta config seed pull')
      .description('write the published rows of a collection as seed files')
      .exitOverride()
      .configureOutput({
        writeOut: (text) => ctx.rt.io.out(text),
        writeErr: (text) => ctx.rt.io.err(text),
        outputError: () => {},
      })
      .showSuggestionAfterError(false)
      .action(() => {}),
  );
  const { args, options } = parse(command, more);
  const connection = resolveConnection(ctx.rt, ctx.verbose, ctx.profile);
  return runSeedPull(ctx, connection, {
    collection: args[0] as string,
    filters: listOf(options, 'filter'),
    out: stringOf(options, 'out') ?? '.',
  });
}

export async function dispatch(ctx: Context, args: readonly string[]): Promise<Result> {
  const [name, verb, ...rest] = args;
  if (name === 'seed') return seedCommand(ctx, args.slice(1));
  if (name === undefined) {
    const connection = resolveConnection(ctx.rt, ctx.verbose, ctx.profile);
    return typesResult(await readTypes(ctx, connection));
  }
  if (isHelp(name)) return help(ctx);
  if (verb !== undefined && (WRITE_VERBS as readonly string[]).includes(verb)) refuseUnconfirmable(ctx, rest);
  const connection = resolveConnection(ctx.rt, ctx.verbose, ctx.profile);
  const type = typeOrFail(await readTypes(ctx, connection), name);
  const verbs = verbsOf(type);
  if (verb === undefined || isHelp(verb)) {
    return {
      data: { type: type.name, verbs },
      text: `Usage: kelta config ${type.name} <verb> [arguments]\n\nVerbs:\n${verbLines(verbs)}`,
    };
  }
  if ((WRITE_VERBS as readonly string[]).includes(verb) && type.readOnly) {
    throw new CliError('CONFIG_TYPE_READ_ONLY', `${type.name} is read-only: it has no ${verb}`);
  }
  if (!(verbs as string[]).includes(verb)) {
    throw new CliError('INVALID_ARGUMENTS', `'${verb}' is not a verb; one of ${verbs.join(', ')}`);
  }
  return runVerb(ctx, connection, type, verb as Verb, rest);
}
