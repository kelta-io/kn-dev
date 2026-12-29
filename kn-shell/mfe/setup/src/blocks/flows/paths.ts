// Path suggestions (kn-dev spec p3/13 C9): what the run state will hold. `$.input` from the input
// schema, `$.record` and `$.record.attributes.<field>` from the trigger's collection, `$.trigger` from the trigger type's
// `runState`, `$.run`, each other state's result at its `resultPath` typed by its tool's
// `outputSchema`, and in a map's iterator `$.item`, `$.index` and `$.context`. Any path may be
// typed: the server checks it.
import { isObject, type JsonObject, type Machine, type MachinePath, machineAt, typeOfState } from './document.ts';
import { type FlowSummary, outputSchema, type Tool } from './parameters.ts';

const MAX_DEPTH = 3;
const SIMPLE = /^[A-Za-z_][A-Za-z0-9_]*$/;

const member = (base: string, name: string): string =>
  SIMPLE.test(name) ? `${base}.${name}` : `${base}['${name.replaceAll("'", "\\'")}']`;

/** `base` and each property path of `schema`, depth first, up to three levels. */
export function schemaPaths(base: string, schema: unknown, depth = 0): readonly string[] {
  const paths = [base];
  if (!isObject(schema) || !isObject(schema.properties) || depth >= MAX_DEPTH) {
    return paths;
  }
  for (const [name, property] of Object.entries(schema.properties)) {
    paths.push(...schemaPaths(member(base, name), property, depth + 1));
  }
  return paths;
}

export interface SuggestionContext {
  readonly definition: JsonObject;
  /** The machine of the state being edited. */
  readonly path: MachinePath;
  /** The state being edited: its own result is not offered. */
  readonly state: string;
  /** The flow's input schema, or the read-only one its trigger's catalog row gives (C10). */
  readonly inputSchema: JsonObject | null;
  /** The trigger type's `runState`. */
  readonly runState: JsonObject | null;
  /** The field names of the trigger's collection, when its config names one. */
  readonly recordFields: readonly string[] | null;
  readonly tools: readonly Tool[];
  readonly flows: readonly FlowSummary[];
}

const RUN = ['$.run', '$.run.id', '$.run.flow', '$.run.version', '$.run.startedAt'];

/** A singular `resultPath` (names only) as a base path, or null. */
const resultBase = (value: unknown): string | null =>
  typeof value === 'string' && /^\$(\.[A-Za-z_][A-Za-z0-9_]*)+$/.test(value) ? value : null;

function results(machine: Machine, context: SuggestionContext): readonly string[] {
  const found: string[] = [];
  for (const [name, state] of Object.entries(machine.states)) {
    const base = resultBase(state.resultPath);
    if (name === context.state || base === null) {
      continue;
    }
    const schema =
      typeOfState(state) === 'task'
        ? outputSchema(
            context.tools.find((tool) => tool.key === state.tool),
            context.flows,
          )
        : null;
    found.push(...schemaPaths(base, schema));
  }
  return found;
}

/**
 * The collection a trigger's record is of: its config's literal `collection`, when the trigger
 * type's `runState` holds a record (spec p8/40 R34). Null for any other trigger.
 */
export function recordCollectionOf(trigger: JsonObject, runState: unknown): string | null {
  const members = isObject(runState) && isObject(runState.properties) ? runState.properties : {};
  const collection = isObject(trigger.config) ? trigger.config.collection : undefined;
  return Object.hasOwn(members, 'record') && typeof collection === 'string' && collection !== '' ? collection : null;
}

/** Every suggestion for the field being edited, without duplicates, in a stable order. */
export function suggestions(context: SuggestionContext): readonly string[] {
  const found: string[] = [];
  const inIterator = context.path[context.path.length - 1] === 'iterator';
  if (inIterator) {
    found.push('$.item', '$.index', '$.context');
  }
  found.push(...schemaPaths('$.input', context.inputSchema));
  if (context.recordFields !== null) {
    // A record trigger's state holds `{type, id, attributes, references}` (kn-dev spec p8/40 R34).
    found.push('$.record', '$.record.id');
    found.push(...context.recordFields.map((field) => member('$.record.attributes', field)));
  }
  const trigger =
    isObject(context.runState) && isObject(context.runState.properties)
      ? context.runState.properties.trigger
      : undefined;
  found.push(...schemaPaths('$.trigger', trigger));
  found.push(...RUN);
  found.push(...results(machineAt(context.definition, context.path), context));
  return [...new Set(found)];
}

/** The suggestions that continue what was typed (all of them for an empty field). */
export function matching(all: readonly string[], typed: string): readonly string[] {
  const needle = typed.trim();
  return needle === '' ? all : all.filter((path) => path.startsWith(needle) && path !== needle);
}
