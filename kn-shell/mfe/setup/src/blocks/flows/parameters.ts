// A task's parameters (kn-dev spec p3/13 C8): the generated form of spec p2/19 over the tool's
// `inputSchema` (a subflow tool: its flow's), and per field a choice of a value or "from the run":
// a path field is the `.$` key at its depth (spec p3/02 C2, D14) holding a JSONPath. The tool's
// `retry`, `timeoutSeconds` and `maxTimeoutSeconds` are placeholders and limits, never written.
import { isObject, type Json, type JsonObject } from './document.ts';

export const DYNAMIC = '.$';

/** A `flow-tools` row as the designer reads it. */
export interface Tool {
  readonly key: string;
  readonly displayName: string;
  readonly description?: string | null;
  readonly category?: string | null;
  readonly kind: string;
  readonly inputSchema?: JsonObject | null;
  readonly outputSchema?: JsonObject | null;
  readonly errors?: readonly string[] | null;
  readonly triggerTypes?: readonly string[] | null;
  readonly timeoutSeconds?: number | null;
  readonly maxTimeoutSeconds?: number | null;
  readonly retry?: JsonObject | null;
  readonly configEditor?: string | null;
  readonly flow?: string | null;
}

/** A flow as the designer reads its siblings: a subflow tool's form is its flow's input (C8). */
export interface FlowSummary {
  readonly name: string;
  readonly inputSchema?: JsonObject | null;
  readonly outputSchema?: JsonObject | null;
}

/** Whether a tool is offered for a flow of `triggerType` (C8): no list, or a list naming it. */
export const usableFrom = (tool: Tool, triggerType: string): boolean =>
  tool.triggerTypes === null ||
  tool.triggerTypes === undefined ||
  tool.triggerTypes.length === 0 ||
  tool.triggerTypes.includes(triggerType);

/** The schema a task's parameters are edited with (C8), or null when there is none. */
export function parameterSchema(tool: Tool | undefined, flows: readonly FlowSummary[]): JsonObject | null {
  if (tool === undefined) {
    return null;
  }
  if (tool.kind === 'flow') {
    return flows.find((flow) => flow.name === tool.flow)?.inputSchema ?? null;
  }
  return tool.inputSchema ?? null;
}

/** The output schema a task's result is typed by (C9). */
export function outputSchema(tool: Tool | undefined, flows: readonly FlowSummary[]): JsonObject | null {
  if (tool === undefined) {
    return null;
  }
  if (tool.kind === 'flow') {
    return flows.find((flow) => flow.name === tool.flow)?.outputSchema ?? null;
  }
  return tool.outputSchema ?? null;
}

const segmentsOf = (pointer: string): readonly string[] =>
  pointer
    .split('/')
    .slice(1)
    .map((segment) => segment.replaceAll('~1', '/').replaceAll('~0', '~'));

function parentAt(parameters: JsonObject, segments: readonly string[]): JsonObject | null {
  let current: Json = parameters;
  for (const segment of segments) {
    if (!isObject(current)) {
      return null;
    }
    current = current[segment];
  }
  return isObject(current) ? current : null;
}

function writeAt(
  parameters: JsonObject,
  segments: readonly string[],
  update: (parent: JsonObject) => JsonObject,
): JsonObject {
  if (segments.length === 0) {
    return update(parameters);
  }
  const [head, ...rest] = segments as [string, ...string[]];
  const child = isObject(parameters[head]) ? (parameters[head] as JsonObject) : {};
  return { ...parameters, [head]: writeAt(child, rest, update) };
}

/** Whether the field at `pointer` (from the parameters' root) reads the run (C8). */
export function isPathField(parameters: JsonObject, pointer: string): boolean {
  const segments = segmentsOf(pointer);
  const name = segments[segments.length - 1];
  const parent = parentAt(parameters, segments.slice(0, -1));
  return name !== undefined && parent !== null && Object.hasOwn(parent, `${name}${DYNAMIC}`);
}

/** The JSONPath of a path field, or ''. */
export function pathOf(parameters: JsonObject, pointer: string): string {
  const segments = segmentsOf(pointer);
  const name = segments[segments.length - 1] ?? '';
  const value = parentAt(parameters, segments.slice(0, -1))?.[`${name}${DYNAMIC}`];
  return typeof value === 'string' ? value : '';
}

/**
 * Switches the field at `pointer` between a value and "from the run" (C8): the value key and the
 * `.$` key never both exist. Switching drops what the other mode held.
 */
export function setFieldMode(parameters: JsonObject, pointer: string, mode: 'value' | 'path'): JsonObject {
  const segments = segmentsOf(pointer);
  const name = segments[segments.length - 1];
  if (name === undefined) {
    return parameters;
  }
  return writeAt(parameters, segments.slice(0, -1), (parent) => {
    const { [name]: _value, [`${name}${DYNAMIC}`]: _path, ...rest } = parent;
    return mode === 'path' ? { ...rest, [`${name}${DYNAMIC}`]: '' } : rest;
  });
}

/** Writes a path field's JSONPath. */
export function setPath(parameters: JsonObject, pointer: string, path: string): JsonObject {
  const segments = segmentsOf(pointer);
  const name = segments[segments.length - 1];
  if (name === undefined) {
    return parameters;
  }
  return writeAt(parameters, segments.slice(0, -1), (parent) => ({ ...parent, [`${name}${DYNAMIC}`]: path }));
}

/** What the generated form edits: the parameters without their `.$` keys. */
export function formValue(parameters: JsonObject): JsonObject {
  return Object.fromEntries(
    Object.entries(parameters)
      .filter(([key]) => !key.endsWith(DYNAMIC))
      .map(([key, value]) => [key, isObject(value) ? formValue(value) : value]),
  );
}

/**
 * The parameters after the form changed `next` (C8): the `.$` keys the form never sees come back,
 * at every depth the form value still has an object.
 */
export function withPathFields(next: JsonObject, previous: JsonObject): JsonObject {
  const merged: Record<string, Json> = {};
  for (const [key, value] of Object.entries(next)) {
    const before = previous[key];
    merged[key] = isObject(value) && isObject(before) ? withPathFields(value, before) : value;
  }
  for (const [key, value] of Object.entries(previous)) {
    if (key.endsWith(DYNAMIC) && !Object.hasOwn(next, key.slice(0, -DYNAMIC.length))) {
      merged[key] = value;
    }
  }
  return merged;
}

/** A state's parameters as an object (absent: empty). */
export const parametersOf = (state: JsonObject): JsonObject => (isObject(state.parameters) ? state.parameters : {});

/** The state with `parameters`; an empty object removes the member. */
export function withParameters(state: JsonObject, parameters: JsonObject): JsonObject {
  const { parameters: _old, ...rest } = state;
  return Object.keys(parameters).length === 0 ? rest : { ...rest, parameters };
}
