// The flow designer's document model (kn-dev spec p3/13 C4, C6, C7): the designer edits a flow's
// `definition` in place, at state pointers, and never converts it to a node model and back. Every
// member it has no control for (`comment`, `resultSelector`, a member a later schema adds) stays as
// it was. Every function here is pure: it takes a definition and returns a new one.
//
// A machine (`startAt`, `states`) is the definition itself, a parallel's branch or a map's
// iterator. A machine path is the pointer segments from the definition to it: `[]`,
// `['states', 'Fan', 'branches', '0']`, `['states', 'Each', 'iterator']`. A state pointer is the
// machine's pointer followed by `/states/<name>`.

export type Json = unknown;
export type JsonObject = Readonly<Record<string, Json>>;
export type MachinePath = readonly string[];

/** The state types the palette offers besides tools (C8). */
export const STATE_TYPES = ['task', 'choice', 'pass', 'wait', 'parallel', 'map', 'succeed', 'fail'] as const;
export type StateType = (typeof STATE_TYPES)[number];

/** The state-name grammar of `flow-definition.v1`. */
export const STATE_NAME = /^[A-Za-z][A-Za-z0-9_-]{0,79}$/;

/** States that leave by `next` or `end: true`, never both (C6 b). */
const EXITS: ReadonlySet<string> = new Set(['task', 'pass', 'wait', 'parallel', 'map']);
/** States that may catch errors (C6 e). */
const CATCHERS: ReadonlySet<string> = new Set(['task', 'parallel', 'map']);

export const isObject = (value: Json): value is JsonObject =>
  typeof value === 'object' && value !== null && !Array.isArray(value);

const objectOf = (value: Json): JsonObject => (isObject(value) ? value : {});
const arrayOf = (value: Json): readonly Json[] => (Array.isArray(value) ? value : []);

const escapeSegment = (segment: string): string => segment.replaceAll('~', '~0').replaceAll('/', '~1');

/** `/states/Fan/branches/0` for a machine path. */
export function machinePointer(path: MachinePath): string {
  return path.map((segment) => `/${escapeSegment(segment)}`).join('');
}

/** The state pointer of `name` in the machine at `path`. */
export function statePointer(path: MachinePath, name: string): string {
  return `${machinePointer(path)}/states/${escapeSegment(name)}`;
}

/** The value at `path` below `root`, or undefined. */
export function getIn(root: Json, path: readonly string[]): Json {
  let value: Json = root;
  for (const segment of path) {
    if (Array.isArray(value)) {
      value = value[Number(segment)];
    } else if (isObject(value)) {
      value = value[segment];
    } else {
      return undefined;
    }
  }
  return value;
}

/** A copy of `root` with `value` at `path`; parents are copied, siblings shared. */
export function setIn(root: Json, path: readonly string[], value: Json): Json {
  if (path.length === 0) {
    return value;
  }
  const [head, ...rest] = path as [string, ...string[]];
  if (Array.isArray(root)) {
    const copy = [...root];
    copy[Number(head)] = setIn(root[Number(head)], rest, value);
    return copy;
  }
  const object = objectOf(root);
  return { ...object, [head]: setIn(object[head], rest, value) };
}

export interface Machine {
  readonly startAt?: string;
  readonly states: Readonly<Record<string, JsonObject>>;
  readonly [member: string]: Json;
}

/** The machine at `path`, read leniently: a missing `states` is empty. */
export function machineAt(definition: Json, path: MachinePath): Machine {
  const machine = objectOf(getIn(definition, path));
  const states = Object.fromEntries(
    Object.entries(objectOf(machine.states)).map(([name, state]) => [name, objectOf(state)]),
  );
  return { ...machine, states } as Machine;
}

function withMachine(definition: Json, path: MachinePath, machine: JsonObject): JsonObject {
  return objectOf(setIn(definition, path, machine));
}

/** A state's type, or '' for a state without one. */
export const typeOfState = (state: JsonObject | undefined): string =>
  typeof state?.type === 'string' ? state.type : '';

/** The machines a state holds: a parallel's branches, a map's iterator. */
export function childMachines(path: MachinePath, name: string, state: JsonObject): readonly MachinePath[] {
  const base = [...path, 'states', name];
  if (typeOfState(state) === 'parallel') {
    return arrayOf(state.branches).map((_, index) => [...base, 'branches', String(index)]);
  }
  if (typeOfState(state) === 'map' && isObject(state.iterator)) {
    return [[...base, 'iterator']];
  }
  return [];
}

/** Every state of the definition with its machine, depth first. */
export function everyState(definition: Json, path: MachinePath = []): readonly { path: MachinePath; name: string }[] {
  const found: { path: MachinePath; name: string }[] = [];
  for (const [name, state] of Object.entries(machineAt(definition, path).states)) {
    found.push({ path, name });
    for (const child of childMachines(path, name, state)) {
      found.push(...everyState(definition, child));
    }
  }
  return found;
}

/** Every state pointer of the definition. */
export function statePointers(definition: Json): ReadonlySet<string> {
  return new Set(everyState(definition).map(({ path, name }) => statePointer(path, name)));
}

/** The handles a state leaves by (C6 e): `next`, `default`, `choice:<i>`, `catch:<i>`. */
export type Handle = 'next' | 'default' | `choice:${number}` | `catch:${number}`;

export interface Transition {
  readonly from: string;
  readonly handle: Handle;
  readonly to: string;
}

/** Each transition of a state, in handle order. */
export function transitionsOf(name: string, state: JsonObject): readonly Transition[] {
  const found: Transition[] = [];
  if (typeof state.next === 'string') {
    found.push({ from: name, handle: 'next', to: state.next });
  }
  arrayOf(state.choices).forEach((rule, index) => {
    const next = objectOf(rule).next;
    if (typeof next === 'string') {
      found.push({ from: name, handle: `choice:${index}`, to: next });
    }
  });
  if (typeof state.default === 'string') {
    found.push({ from: name, handle: 'default', to: state.default });
  }
  arrayOf(state.catch).forEach((catcher, index) => {
    const next = objectOf(catcher).next;
    if (typeof next === 'string') {
      found.push({ from: name, handle: `catch:${index}`, to: next });
    }
  });
  return found;
}

/** Every transition of a machine. */
export function transitions(machine: Machine): readonly Transition[] {
  return Object.entries(machine.states).flatMap(([name, state]) => transitionsOf(name, state));
}

/** The handles a state may have, whether used or not (C6 e). */
export function handlesOf(state: JsonObject): readonly Handle[] {
  const type = typeOfState(state);
  const handles: Handle[] = [];
  if (EXITS.has(type)) {
    handles.push('next');
  }
  if (type === 'choice') {
    for (const index of arrayOf(state.choices).keys()) {
      handles.push(`choice:${index}`);
    }
    handles.push('default');
  }
  if (CATCHERS.has(type)) {
    for (const index of arrayOf(state.catch).keys()) {
      handles.push(`catch:${index}`);
    }
  }
  return handles;
}

/** A state's member-wise rename of every transition from `from` to `to` (`to` null removes it). */
function redirect(state: JsonObject, from: string, to: string | null): JsonObject {
  let next: Record<string, Json> = { ...state };
  if (state.next === from) {
    if (to === null) {
      const { next: _gone, ...rest } = next;
      next = EXITS.has(typeOfState(state)) ? { ...rest, end: true } : rest;
    } else {
      next.next = to;
    }
  }
  if (state.default === from) {
    if (to === null) {
      const { default: _gone, ...rest } = next;
      next = rest;
    } else {
      next.default = to;
    }
  }
  if (Array.isArray(state.choices)) {
    const choices = state.choices
      .filter((rule) => to !== null || objectOf(rule).next !== from)
      .map((rule) => (objectOf(rule).next === from ? { ...objectOf(rule), next: to } : rule));
    next.choices = choices;
  }
  if (Array.isArray(state.catch)) {
    const catchers = state.catch
      .filter((catcher) => to !== null || objectOf(catcher).next !== from)
      .map((catcher) => (objectOf(catcher).next === from ? { ...objectOf(catcher), next: to } : catcher));
    if (catchers.length === 0 && to === null) {
      const { catch: _gone, ...rest } = next;
      next = rest;
    } else {
      next.catch = catchers;
    }
  }
  return next;
}

/** Every state name used anywhere in the definition (C6 a: new names are free across all of it). */
export function namesInDefinition(definition: Json): ReadonlySet<string> {
  return new Set(everyState(definition).map(({ name }) => name));
}

const capitalized = (type: string): string => `${type.charAt(0).toUpperCase()}${type.slice(1)}`;

/** `<Type><n>` with the lowest `n` free in the whole definition (C6 a). */
export function newStateName(definition: Json, type: string, taken: ReadonlySet<string> = new Set()): string {
  const used = new Set([...namesInDefinition(definition), ...taken]);
  for (let n = 1; ; n += 1) {
    const name = `${capitalized(type)}${n}`;
    if (!used.has(name)) {
      return name;
    }
  }
}

/** Why a name cannot be given to a state of `machine`, or null. */
export function nameProblem(machine: Machine, name: string, current?: string): 'grammar' | 'taken' | null {
  if (!STATE_NAME.test(name)) {
    return 'grammar';
  }
  if (name !== current && Object.hasOwn(machine.states, name)) {
    return 'taken';
  }
  return null;
}

/** A layout's positions, keyed by state pointer (kn-protocol flow-layout.v1). */
export type Positions = Readonly<Record<string, { readonly x: number; readonly y: number }>>;

/** Renames the keys under `fromPointer` (the state and its nested machines) to `toPointer`. */
export function movePositions(positions: Positions, fromPointer: string, toPointer: string): Positions {
  return Object.fromEntries(
    Object.entries(positions).map(([key, value]) =>
      key === fromPointer || key.startsWith(`${fromPointer}/`)
        ? [`${toPointer}${key.slice(fromPointer.length)}`, value]
        : [key, value],
    ),
  );
}

/** Drops the keys under any of `pointers`. */
export function dropPositions(positions: Positions, pointers: readonly string[]): Positions {
  return Object.fromEntries(
    Object.entries(positions).filter(
      ([key]) => !pointers.some((pointer) => key === pointer || key.startsWith(`${pointer}/`)),
    ),
  );
}

export interface Edit {
  readonly definition: JsonObject;
  readonly positions: Positions;
}

/**
 * Renames a state (C6 a): every transition to it in its machine (`startAt`, `next`, `default`, a
 * rule's and a catcher's `next`) and its layout keys follow. The caller checks `nameProblem` first.
 */
export function renameState(edit: Edit, path: MachinePath, from: string, to: string): Edit {
  const machine = machineAt(edit.definition, path);
  if (from === to || !Object.hasOwn(machine.states, from)) {
    return edit;
  }
  const states = Object.fromEntries(
    Object.entries(machine.states).map(([name, state]) => [name === from ? to : name, redirect(state, from, to)]),
  );
  const renamed: JsonObject = { ...machine, states, ...(machine.startAt === from ? { startAt: to } : {}) };
  return {
    definition: withMachine(edit.definition, path, renamed),
    positions: movePositions(edit.positions, statePointer(path, from), statePointer(path, to)),
  };
}

/** The skeleton of a new state of `type` (a task names its tool). */
export function skeleton(type: string, tool?: string): JsonObject {
  switch (type) {
    case 'task':
      return { type: 'task', tool: tool ?? '' };
    case 'choice':
      return { type: 'choice', choices: [] };
    case 'wait':
      return { type: 'wait', seconds: 60 };
    case 'parallel':
      return { type: 'parallel', branches: [{ startAt: 'Branch1', states: { Branch1: { type: 'succeed' } } }] };
    case 'map':
      return { type: 'map', iterator: { startAt: 'Item1', states: { Item1: { type: 'succeed' } } } };
    case 'fail':
      return { type: 'fail' };
    default:
      return { type };
  }
}

/**
 * Adds a state of `type` (C20): after `after`, taking over its `next` (or its `end`), else alone.
 * A state that leaves by `next` and has nowhere to go ends. Returns the edit and the new name.
 */
export function addState(
  definition: JsonObject,
  path: MachinePath,
  type: string,
  options: {
    readonly after?: string | undefined;
    readonly exit?: Handle | undefined;
    readonly tool?: string | undefined;
    readonly name?: string | undefined;
    /** The members the step's editor starts it with, by its name (kn-dev spec p8/42 R26). */
    readonly start?: ((name: string) => JsonObject) | undefined;
  } = {},
): { readonly definition: JsonObject; readonly name: string } {
  const machine = machineAt(definition, path);
  const name = options.name ?? newStateName(definition, type);
  let added: JsonObject = { ...skeleton(type, options.tool), ...options.start?.(name) };
  let states: Record<string, JsonObject> = { ...machine.states };
  const after = options.after === undefined ? undefined : states[options.after];
  if (options.after && options.exit) {
    const edge = transitions(machine).find((edge) => edge.from === options.after && edge.handle === options.exit);
    if (edge && (EXITS.has(type) || type === 'choice')) {
      added = type === 'choice' ? { ...added, default: edge.to } : { ...added, next: edge.to };
      const extended = withMachine(definition, path, { ...machine, states: { ...states, [name]: added } });
      return { definition: connect(extended, path, options.after, options.exit, name), name };
    }
  }
  if (after !== undefined && options.after !== undefined && EXITS.has(typeOfState(after))) {
    if (EXITS.has(type)) {
      added = typeof after.next === 'string' ? { ...added, next: after.next } : { ...added, end: true };
    }
    const { end: _end, ...rest } = after;
    states = { ...states, [options.after]: { ...rest, next: name } };
  } else if (
    after !== undefined &&
    options.after !== undefined &&
    typeOfState(after) === 'choice' &&
    after.default === undefined
  ) {
    states = { ...states, [options.after]: { ...after, default: name } };
    if (EXITS.has(type)) {
      added = { ...added, end: true };
    }
  } else if (EXITS.has(type)) {
    added = { ...added, end: true };
  }
  states[name] = added;
  const startAt =
    machine.startAt === undefined || !Object.hasOwn(machine.states, machine.startAt) ? name : machine.startAt;
  return { definition: withMachine(definition, path, { ...machine, startAt, states }), name };
}

/**
 * Connects `from`'s handle to `to` (C6 b): `next` replaces the old target and removes `end`; a rule
 * or a catcher gets a new `next`; `default` is set. A second connection replaces the first.
 */
export function connect(
  definition: JsonObject,
  path: MachinePath,
  from: string,
  handle: Handle,
  to: string,
): JsonObject {
  const machine = machineAt(definition, path);
  const state = machine.states[from];
  if (state === undefined || !Object.hasOwn(machine.states, to)) {
    return definition;
  }
  let next: JsonObject;
  if (handle === 'next') {
    const { end: _end, ...rest } = state;
    next = { ...rest, next: to };
  } else if (handle === 'default') {
    next = { ...state, default: to };
  } else {
    const [kind, index] = handle.split(':') as ['choice' | 'catch', string];
    const member = kind === 'choice' ? 'choices' : 'catch';
    const list = [...arrayOf(state[member])];
    list[Number(index)] = { ...objectOf(list[Number(index)]), next: to };
    next = { ...state, [member]: list };
  }
  return withMachine(definition, path, { ...machine, states: { ...machine.states, [from]: next } });
}

/**
 * Removes the transition of `from`'s handle (C6 b, d): `next` becomes `end: true`; a rule, a
 * catcher or `default` goes.
 */
export function disconnect(definition: JsonObject, path: MachinePath, from: string, handle: Handle): JsonObject {
  const machine = machineAt(definition, path);
  const state = machine.states[from];
  if (state === undefined) {
    return definition;
  }
  let next: Record<string, Json>;
  if (handle === 'next') {
    const { next: _next, ...rest } = state;
    next = EXITS.has(typeOfState(state)) ? { ...rest, end: true } : rest;
  } else if (handle === 'default') {
    const { default: _default, ...rest } = state;
    next = rest;
  } else {
    const [kind, index] = handle.split(':') as ['choice' | 'catch', string];
    const member = kind === 'choice' ? 'choices' : 'catch';
    const list = arrayOf(state[member]).filter((_, at) => at !== Number(index));
    if (member === 'catch' && list.length === 0) {
      const { catch: _catch, ...rest } = state;
      next = rest;
    } else {
      next = { ...state, [member]: list };
    }
  }
  return withMachine(definition, path, { ...machine, states: { ...machine.states, [from]: next } });
}

/** Makes `name` its machine's start (C6 c). */
export function setStart(definition: JsonObject, path: MachinePath, name: string): JsonObject {
  const machine = machineAt(definition, path);
  return Object.hasOwn(machine.states, name)
    ? withMachine(definition, path, { ...machine, startAt: name })
    : definition;
}

/** The states outside `names` with a transition to one of them (C6 d: named in the confirm). */
export function predecessors(machine: Machine, names: readonly string[]): readonly string[] {
  const targets = new Set(names);
  return [
    ...new Set(
      transitions(machine)
        .filter((t) => targets.has(t.to) && !targets.has(t.from))
        .map((t) => t.from),
    ),
  ];
}

/** Whether `names` may be deleted: never the start (C6 c). */
export function mayDelete(machine: Machine, names: readonly string[]): boolean {
  return names.length > 0 && (machine.startAt === undefined || !names.includes(machine.startAt));
}

/**
 * Deletes states (C6 d): transitions to them are removed (a `next` becomes `end: true`; a rule, a
 * catcher or `default` that names them goes), and so are their layout keys.
 */
export function deleteStates(edit: Edit, path: MachinePath, names: readonly string[]): Edit {
  const machine = machineAt(edit.definition, path);
  if (!mayDelete(machine, names)) {
    return edit;
  }
  const gone = new Set(names);
  const states = Object.fromEntries(
    Object.entries(machine.states)
      .filter(([name]) => !gone.has(name))
      .map(([name, state]) => [name, names.reduce((current, removed) => redirect(current, removed, null), state)]),
  );
  return {
    definition: withMachine(edit.definition, path, { ...machine, states }),
    positions: dropPositions(
      edit.positions,
      names.map((name) => statePointer(path, name)),
    ),
  };
}

/** A copy of states for paste (C6 f). */
export interface Clip {
  readonly states: Readonly<Record<string, JsonObject>>;
}

export function copyStates(machine: Machine, names: readonly string[]): Clip {
  return {
    states: Object.fromEntries(
      names
        .filter((name) => Object.hasOwn(machine.states, name))
        .map((name) => [name, machine.states[name] as JsonObject]),
    ),
  };
}

/**
 * Pastes a clip into the machine at `path` (C6 f): each state gets a free name (its own when free
 * in the definition, else `<name><n>`); transitions among the pasted states follow the new names,
 * and one to a state outside the clip stays only if that state exists in this machine.
 */
export function pasteStates(
  definition: JsonObject,
  path: MachinePath,
  clip: Clip,
): { readonly definition: JsonObject; readonly names: readonly string[] } {
  const machine = machineAt(definition, path);
  const used = new Set([...namesInDefinition(definition)]);
  const renames = new Map<string, string>();
  for (const name of Object.keys(clip.states)) {
    let free = name;
    for (let n = 1; used.has(free); n += 1) {
      free = `${name}${n}`;
    }
    used.add(free);
    renames.set(name, free);
  }
  const states: Record<string, JsonObject> = { ...machine.states };
  for (const [name, original] of Object.entries(clip.states)) {
    let state = original;
    for (const transition of transitionsOf(name, original)) {
      const renamed = renames.get(transition.to);
      if (renamed !== undefined) {
        state = redirect(state, transition.to, `\u0000${renamed}`);
      } else if (!Object.hasOwn(machine.states, transition.to)) {
        state = redirect(state, transition.to, null);
      }
    }
    states[renames.get(name) as string] = unmark(state);
  }
  return {
    definition: withMachine(definition, path, {
      ...machine,
      startAt: machine.startAt ?? renames.values().next().value,
      states,
    }),
    names: [...renames.values()],
  };
}

// Pasting renames in two steps, so a pasted `A` → `B` and `B` → `B1` cannot chain: the first step
// marks a renamed target, the second removes the mark.
function unmark(state: JsonObject): JsonObject {
  const clean = (value: Json): Json =>
    typeof value === 'string' && value.startsWith('\u0000') ? value.slice(1) : value;
  const out: Record<string, Json> = { ...state };
  if (out.next !== undefined) {
    out.next = clean(out.next);
  }
  if (out.default !== undefined) {
    out.default = clean(out.default);
  }
  for (const member of ['choices', 'catch']) {
    if (Array.isArray(out[member])) {
      out[member] = (out[member] as Json[]).map((item) =>
        isObject(item) && item.next !== undefined ? { ...item, next: clean(item.next) } : item,
      );
    }
  }
  return out;
}

/** Adds a branch to a parallel (C7). */
export function addBranch(definition: JsonObject, path: MachinePath, name: string): JsonObject {
  const state = machineAt(definition, path).states[name];
  if (typeOfState(state) !== 'parallel' || state === undefined) {
    return definition;
  }
  const first = newStateName(definition, 'succeed');
  const branches = [...arrayOf(state.branches), { startAt: first, states: { [first]: { type: 'succeed' } } }];
  return objectOf(setIn(definition, [...path, 'states', name], { ...state, branches }));
}

/** Removes a parallel's branch, keeping at least one (C7). */
export function removeBranch(definition: JsonObject, path: MachinePath, name: string, index: number): JsonObject {
  const state = machineAt(definition, path).states[name];
  if (typeOfState(state) !== 'parallel' || state === undefined || arrayOf(state.branches).length < 2) {
    return definition;
  }
  const branches = arrayOf(state.branches).filter((_, at) => at !== index);
  return objectOf(setIn(definition, [...path, 'states', name], { ...state, branches }));
}

/** Moves a parallel's branch by `by` places (C7). */
export function moveBranch(
  definition: JsonObject,
  path: MachinePath,
  name: string,
  index: number,
  by: -1 | 1,
): JsonObject {
  const state = machineAt(definition, path).states[name];
  const branches = [...arrayOf(state?.branches)];
  const target = index + by;
  if (state === undefined || target < 0 || target >= branches.length) {
    return definition;
  }
  [branches[index], branches[target]] = [branches[target], branches[index]];
  return objectOf(setIn(definition, [...path, 'states', name], { ...state, branches }));
}

/** The longest prefix of a pointer inside `definition` that is a state pointer (C11). */
export function stateOfPointer(
  definition: Json,
  pointer: string,
): { path: MachinePath; name: string; member: string } | null {
  const segments = pointer
    .split('/')
    .slice(1)
    .map((segment) => segment.replaceAll('~1', '/').replaceAll('~0', '~'));
  let best: { path: MachinePath; name: string; member: string } | null = null;
  for (let index = 0; index + 1 < segments.length; index += 1) {
    if (segments[index] !== 'states') {
      continue;
    }
    const path = segments.slice(0, index);
    const name = segments[index + 1] as string;
    if (Object.hasOwn(machineAt(definition, path).states, name)) {
      best = {
        path,
        name,
        member: segments
          .slice(index + 2)
          .map((s) => `/${escapeSegment(s)}`)
          .join(''),
      };
    }
  }
  return best;
}
