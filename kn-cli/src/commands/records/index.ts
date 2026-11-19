/**
 * `kelta records list|get|create|update|delete <collection>` and `records search <text>` (kn-dev
 * spec p5/21 C5–C14): a `passthrough` definition, so each verb's arguments are parsed with a
 * commander command of its own and `create`/`update --help` can add the collection's fields. Every
 * verb on a collection reads its definition first (C9): nothing in the binary names a collection.
 */
import { Command } from 'commander';

import type { Connection } from '../../auth/session.ts';
import type { Example } from '../../command.ts';
import { type CommandDefinition, type Context, confirm, type Result, stringOption } from '../../command.ts';
import { resolveConnection } from '../../config/resolve.ts';
import { CliError } from '../../errors.ts';
import { verbOf } from '../describe.ts';
import { assignment, listOption, readObject } from '../shared/input.ts';
import { type Column, cell, ID, LIST_OPTIONS, listResult, pagingOf, readList } from '../shared/lists.ts';
import { call, callOne, type Resource } from '../shared/request.ts';
import { segment } from '../shared/segments.ts';
import { collectValues, writeBody } from './coerce.ts';
import { AUDIT_FIELDS, type Definition, readDefinition } from './definition.ts';
import { applyFilters, parseFilter } from './filter.ts';
import { fieldsHelp } from './help.ts';

const VERB_EXAMPLES: Record<Verb, readonly Example[]> = {
  list: [
    { command: 'kelta records list <collection> --filter <field>=<value> --all', description: 'every matching record' },
  ],
  get: [
    {
      command: 'kelta records get <collection> <id> --include <relationship>',
      description: 'one record with related ones',
    },
  ],
  create: [
    {
      command: 'kelta records create <collection> --set <field>=<value>',
      description: 'create a record, each value typed by its field',
    },
  ],
  update: [
    {
      command: 'kelta records update <collection> <id> --set <field>=<value> --if-match <etag>',
      description: 'change fields unless the record changed',
    },
  ],
  delete: [{ command: 'kelta records delete <collection> <id> --yes', description: 'delete a record' }],
  search: [{ command: 'kelta records search <text> --size 10', description: 'the ten best hits across collections' }],
};

export const VERBS = ['list', 'get', 'create', 'update', 'delete', 'search'] as const;
export type Verb = (typeof VERBS)[number];

export const SUMMARIES: Record<Verb, string> = {
  list: 'list records of a collection (--filter, --sort, --fields, --include, --all)',
  get: 'read one record',
  create: 'create a record (--set field=value, --data)',
  update: 'change the given fields of a record',
  delete: 'delete a record',
  search: 'search every collection you can read',
};

function isHelp(arg: string | undefined): boolean {
  return arg === '--help' || arg === '-h';
}

function collect(value: string, previous: string[] | undefined): string[] {
  return [...(previous ?? []), value];
}

function verbCommand(ctx: Context, verb: Verb): Command {
  return verbArguments(verb)
    .exitOverride()
    .helpOption(false)
    .configureOutput({
      writeOut: (text) => ctx.rt.io.out(text),
      writeErr: (text) => ctx.rt.io.err(text),
      outputError: () => {},
    })
    .showSuggestionAfterError(false)
    .action(() => {});
}

/** A verb's arguments and options; the command manifest lists them (kn-dev spec p5/22 C3). */
export function verbArguments(verb: Verb): Command {
  const command = new Command(`kelta records ${verb}`).description(SUMMARIES[verb]);
  switch (verb) {
    case 'list':
      command
        .argument('<collection>', 'the collection name')
        .option('--filter <field[.op]=value>', 'a filter (repeats, ANDed)', collect)
        .option('--sort <fields>', 'sort fields, - for descending (a,-b)')
        .option('--fields <fields>', 'the fields to read and show (a,b)')
        .option('--include <relationships>', 'related records to include');
      for (const o of LIST_OPTIONS) command.option(o.flags, o.description);
      break;
    case 'get':
      command
        .argument('<collection>', 'the collection name')
        .argument('<id>', 'the record id')
        .option('--fields <fields>', 'the fields to read')
        .option('--include <relationships>', 'related records to include');
      break;
    case 'create':
    case 'update':
      command.argument('<collection>', 'the collection name');
      if (verb === 'update') command.argument('<id>', 'the record id');
      command
        .option('--set <field=value>', 'a field value, typed by the field (repeats)', collect)
        .option('--set-stdin <field>', 'read one secret field value from standard input')
        .option('--data <json>', 'field values as a JSON object: JSON, @file, or - for standard input');
      if (verb === 'update') command.option('--if-match <etag>', 'refuse the write if the record changed (If-Match)');
      break;
    case 'delete':
      command
        .argument('<collection>', 'the collection name')
        .argument('<id>', 'the record id')
        .option('--yes', 'do not ask before deleting');
      break;
    case 'search':
      command.argument('<text>', 'the text to find').option('--size <n>', 'the number of hits (page[size])');
      break;
  }
  return command;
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

/** The value a record shows for `field`: a reference as its id. */
export function fieldValue(record: Resource, field: string): unknown {
  const related = record.relationships?.[field]?.data;
  if (related !== undefined) {
    return related === null ? null : ((related as { id?: unknown }).id ?? null);
  }
  return record.attributes?.[field];
}

/** C7: `id`, the display field, then `--fields` or the first five fields that are not audit fields. */
export function recordColumns(definition: Definition, fields: readonly string[]): Column[] {
  const columns: Column[] = [ID];
  const display = definition.displayField;
  if (display !== null && display !== 'id') columns.push({ header: display, value: (r) => fieldValue(r, display) });
  const shown =
    fields.length > 0
      ? fields.filter((f) => f !== display && f !== 'id')
      : definition.fields
          .map((f) => f.name)
          .filter((name) => !AUDIT_FIELDS.has(name) && name !== display && name !== 'id')
          .slice(0, 5);
  for (const name of shown) columns.push({ header: name, value: (r) => fieldValue(r, name) });
  return columns;
}

function splitList(raw: string | undefined): string[] {
  return raw === undefined
    ? []
    : raw
        .split(',')
        .map((s) => s.trim())
        .filter((s) => s !== '');
}

function configNote(ctx: Context, definition: Definition): void {
  if (definition.kind === 'config') {
    ctx.rt.io.err(
      `note: ${definition.name} is configuration; kelta config ${definition.name} apply plans and applies it\n`,
    );
  }
}

async function runList(ctx: Context, connection: Connection, parsed: Parsed): Promise<Result> {
  const { args, options } = parsed;
  const collection = args[0] as string;
  const filters = listOption(options, 'filter').map(parseFilter);
  const paging = pagingOf(options);
  const name = segment(collection, 'collection name');
  const definition = await readDefinition(ctx, connection, collection);
  const query = new URLSearchParams();
  applyFilters(definition, filters, query);
  const sort = stringOption(options, 'sort');
  if (sort !== undefined) query.set('sort', sort);
  const fields = stringOption(options, 'fields');
  if (fields !== undefined) query.set(`fields[${definition.name}]`, fields);
  const include = stringOption(options, 'include');
  if (include !== undefined) query.set('include', include);
  const outcome = await readList(ctx, connection, `/api/${name}`, query, paging);
  return listResult(outcome, recordColumns(definition, splitList(fields)));
}

function recordText(record: Resource): string {
  const lines = [`id\t${record.id}`];
  for (const [name, value] of Object.entries(record.attributes ?? {})) lines.push(`${name}\t${cell(value)}`);
  for (const name of Object.keys(record.relationships ?? {})) lines.push(`${name}\t${cell(fieldValue(record, name))}`);
  return lines.join('\n');
}

async function runGet(ctx: Context, connection: Connection, parsed: Parsed): Promise<Result> {
  const { args, options } = parsed;
  const [collection, id] = args as [string, string];
  const name = segment(collection, 'collection name');
  const rid = segment(id, 'record id');
  const definition = await readDefinition(ctx, connection, collection);
  const query = new URLSearchParams();
  const fields = stringOption(options, 'fields');
  if (fields !== undefined) query.set(`fields[${definition.name}]`, fields);
  const include = stringOption(options, 'include');
  if (include !== undefined) query.set('include', include);
  const doc = await callOne(ctx, connection, { method: 'GET', path: `/api/${name}/${rid}`, query });
  return { data: doc, text: recordText(doc.data) };
}

async function runWrite(ctx: Context, connection: Connection, verb: 'create' | 'update', parsed: Parsed) {
  const { args, options } = parsed;
  const collection = args[0] as string;
  const name = segment(collection, 'collection name');
  const rid = verb === 'update' ? segment(args[1] as string, 'record id') : null;
  const sets = listOption(options, 'set').map((raw) => assignment(raw, '--set'));
  const stdinField = stringOption(options, 'setStdin');
  const dataRaw = stringOption(options, 'data');
  if (stdinField !== undefined && dataRaw === '-') {
    throw new CliError('INVALID_ARGUMENTS', '--set-stdin and --data - both read standard input');
  }
  const definition = await readDefinition(ctx, connection, collection);
  // Every name and value is checked before anything is read from standard input or sent.
  collectValues(definition, {}, sets, null);
  const data = dataRaw === undefined ? {} : await readObject(ctx.rt, dataRaw, '--data');
  const stdin =
    stdinField === undefined
      ? null
      : { field: stdinField, value: await ctx.rt.io.readSecretLine(`${definition.name}.${stdinField}: `) };
  const values = collectValues(definition, data, sets, stdin);
  if (verb === 'update' && values.size === 0) {
    throw new CliError('INVALID_ARGUMENTS', 'nothing to update: pass --set, --set-stdin or --data');
  }
  const body = writeBody(definition, values);
  const resource: Record<string, unknown> = { type: definition.name, attributes: body.attributes };
  if (rid !== null) resource.id = decodeURIComponent(rid);
  if (Object.keys(body.relationships).length > 0) resource.relationships = body.relationships;
  configNote(ctx, definition);
  const ifMatch = stringOption(options, 'ifMatch');
  const doc = await callOne(ctx, connection, {
    method: verb === 'create' ? 'POST' : 'PATCH',
    path: rid === null ? `/api/${name}` : `/api/${name}/${rid}`,
    body: { data: resource },
    ...(ifMatch === undefined ? {} : { headers: { 'If-Match': ifMatch } }),
  });
  return { data: doc, text: `${verb === 'create' ? 'created' : 'updated'} ${definition.name} ${doc.data.id}` };
}

async function runDelete(ctx: Context, parsed: Parsed): Promise<Result> {
  const { args, options } = parsed;
  const [collection, id] = args as [string, string];
  const name = segment(collection, 'collection name');
  const rid = segment(id, 'record id');
  await confirm(ctx, options.yes === true, `Delete ${collection} ${id}?`);
  const connection = resolveConnection(ctx.rt, ctx.verbose, ctx.profile);
  const definition = await readDefinition(ctx, connection, collection);
  configNote(ctx, definition);
  await call(ctx, connection, { method: 'DELETE', path: `/api/${name}/${rid}` });
  return { data: { meta: { deleted: { type: definition.name, id } } }, text: `deleted ${definition.name} ${id}` };
}

/** C13: `filter[text]` and `page[size]`; the server owns the length rules, the clamp and the order. */
async function runSearch(ctx: Context, connection: Connection, parsed: Parsed): Promise<Result> {
  const { args, options } = parsed;
  const paging = { ...pagingOf(options), all: false };
  const query = new URLSearchParams({ 'filter[text]': args[0] as string });
  const outcome = await readList(ctx, connection, '/api/_search', query, paging);
  const rank = new Map(outcome.data.map((hit, i) => [hit, i + 1]));
  return listResult({ ...outcome, more: false }, [
    { header: 'collection', value: (r) => r.type },
    { header: 'display', value: (r) => r.meta?.label },
    ID,
    { header: 'rank', value: (r) => rank.get(r) },
  ]);
}

const USAGE = `Usage: kelta records <verb> [arguments]\n\nVerbs:\n${VERBS.map((v) => `  ${v.padEnd(8)}${SUMMARIES[v]}`).join('\n')}`;

function checkSegments(args: readonly string[]): void {
  args.forEach((a, i) => {
    segment(a, i === 0 ? 'collection name' : 'record id');
  });
}

export async function dispatch(ctx: Context, args: readonly string[]): Promise<Result> {
  const [verb, ...rest] = args;
  if (verb === undefined || isHelp(verb)) return { data: { verbs: VERBS }, text: USAGE };
  if (!(VERBS as readonly string[]).includes(verb)) {
    throw new CliError('INVALID_ARGUMENTS', `'${verb}' is not a records verb; one of ${VERBS.join(', ')}`);
  }
  const command = verbCommand(ctx, verb as Verb);
  if (rest.some(isHelp)) {
    const help = command.helpInformation().trimEnd();
    const collection = rest.find((a) => !a.startsWith('-'));
    if ((verb === 'create' || verb === 'update') && collection !== undefined) {
      return { data: null, text: `${help}\n\n${await fieldsHelp(ctx, collection)}` };
    }
    return { data: null, text: help };
  }
  const parsed = parse(command, rest);
  if (verb === 'delete') return runDelete(ctx, parsed);
  if (verb === 'list' || verb === 'get') {
    // Arguments are checked before the connection is read or a request is sent (C8, C10).
    checkSegments(parsed.args);
    for (const raw of listOption(parsed.options, 'filter')) parseFilter(raw);
    pagingOf(parsed.options);
  }
  if (verb === 'create' || verb === 'update') {
    checkSegments(parsed.args);
    for (const raw of listOption(parsed.options, 'set')) assignment(raw, '--set');
  }
  const connection = resolveConnection(ctx.rt, ctx.verbose, ctx.profile);
  switch (verb as Exclude<Verb, 'delete'>) {
    case 'list':
      return runList(ctx, connection, parsed);
    case 'get':
      return runGet(ctx, connection, parsed);
    case 'create':
      return runWrite(ctx, connection, 'create', parsed);
    case 'update':
      return runWrite(ctx, connection, 'update', parsed);
    case 'search':
      return runSearch(ctx, connection, parsed);
  }
}

export const records: CommandDefinition = {
  group: null,
  name: 'records',
  summary: "Read and change any collection's records, typed by its definition (kelta records --help)",
  arguments: [{ name: 'args', description: '<verb> <collection> [arguments]', required: false }],
  options: [],
  dangerous: true,
  requiresSession: true,
  examples: [
    {
      command: 'kelta records list <collection> --filter <field>=<value> --sort -createdAt --max 20',
      description: 'records of a collection',
    },
    { command: 'kelta records search <text>', description: 'search every collection you can read' },
  ],
  asks: (args) => args[0] === 'delete',
  passthrough: true,
  verbs: VERBS.map((verb) =>
    verbOf({
      command: `kelta records ${verb}`,
      verb,
      summary: SUMMARIES[verb],
      parser: verbArguments(verb),
      examples: VERB_EXAMPLES[verb],
      ...(verb === 'create' || verb === 'update' ? { flagsFrom: `kelta records ${verb} <collection> --help` } : {}),
    }),
  ),
  run: (ctx, args) => dispatch(ctx, args),
};
