/**
 * The client's own structural checks of a view definition (spec p2/29 R5, R17): what the server
 * validator refuses, enforced again on what the runtime receives, because a skewed or malformed
 * server cannot be trusted to have run them. The server stays the authority; formula typing has
 * no check here. kn-protocol's `view-corpus.v1.json` keeps these checks in step with Core.
 */
import type { ViewRenderDocumentEffectiveLimits } from '@kn/sdk';
import { isToken as isRelativeToken } from '../relative.ts';
import { isRichTextDocument } from '../richText.ts';
import { FORBIDDEN_NAMES, isRecord, type ValueSchema, valueProblem } from './values.ts';

export interface ViewProblem {
  /** One of `view-validation.v1`'s diagnostic codes. */
  readonly code: string;
  /** A JSON pointer rooted at the definition. */
  readonly pointer: string;
}

/** What the checks need of a component: the compiled table's shape (`compiled.json`). */
export interface ViewComponentContract {
  readonly key: string;
  readonly version: string;
  readonly props: ValueSchema;
  readonly slots: readonly {
    readonly name: string;
    readonly multiple: boolean;
    /** The keys a node in the slot may have (kn-dev spec p2/44 R3); absent takes any. */
    readonly accepts?: readonly string[] | undefined;
  }[];
  readonly events: readonly string[];
  /** Where it runs (kn-dev spec ops/ui-portability R1); absent reads as `runtime` (R4a). */
  readonly surface?: 'runtime' | 'authoring' | null;
  /** The renderers that draw it (R2); absent reads as web only (R4a). */
  readonly renderers?: readonly string[] | null;
  /** Its state initializer (kn-dev spec p2/43 R31); absent is none. */
  readonly stateInit?: string | null | undefined;
}

/**
 * Whether a contract is authoring code (kn-dev spec ops/ui-portability R6): `surface` decides; a
 * contract with no `surface` is authoring only when it ships in the setup bundle (fails closed).
 */
export function isAuthoring(contract: ViewComponentContract & { readonly bundle?: string | null }): boolean {
  return contract.surface == null ? contract.bundle === 'setup' : contract.surface === 'authoring';
}

const NAME = /^[a-z][A-Za-z0-9]*$/;
const NODE_ID = /^[A-Za-z][A-Za-z0-9_-]{0,63}$/;
const KEY = /^[a-z][a-z0-9-]*(\.[a-z][a-z0-9-]*)+$/;
const FIELD = /^[a-zA-Z][a-zA-Z0-9_]*$/;
const MESSAGE_KEY = /^[a-z][a-zA-Z0-9]*(\.[a-zA-Z0-9-]+)+$/;
const VERSION = /^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$/;
const RESERVED = new Set(['links', 'relationships']);
const STATE_TYPES = new Set(['string', 'boolean', 'integer', 'array', 'object', 'null']);
const STATE_KEYWORDS = new Set([
  'type',
  'maxLength',
  'minLength',
  'pattern',
  'enum',
  'format',
  'minimum',
  'maximum',
  'items',
  'maxItems',
  'properties',
  'required',
  'additionalProperties',
  'x-kn-formula-type',
]);
const MAX_SAFE = Number.MAX_SAFE_INTEGER;
/** Refuses a nesting no bounded view has, before a recursive walk could exhaust the stack. */
const MAX_WALK_DEPTH = 256;

/** A `module-route` source's query name: a name or one bracketed member; `page` is the runtime's. */
const QUERY_NAME = /^[a-z][A-Za-z0-9]*(\[[a-z][A-Za-z0-9]*\])?$/;
const isQueryName = (value: string): boolean =>
  value.length <= 64 && QUERY_NAME.test(value) && !/^page(\[|$)/.test(value);

const isName = (value: unknown): value is string =>
  typeof value === 'string' &&
  NAME.test(value) &&
  value.length <= 64 &&
  !FORBIDDEN_NAMES.has(value) &&
  !RESERVED.has(value);
const isField = (value: unknown): value is string =>
  typeof value === 'string' && FIELD.test(value) && value.length <= 100 && !RESERVED.has(value);
/** A collection's name as `view.v1` `$defs/collectionName` spells it (kn-dev spec p8/35 R1). */
const COLLECTION = /^[a-z][a-z0-9_-]*$/;
const isCollection = (value: unknown): value is string =>
  typeof value === 'string' && COLLECTION.test(value) && value.length <= 100 && !RESERVED.has(value);

/** Every member but these makes an object a different shape. */
function onlyMembers(value: Readonly<Record<string, unknown>>, allowed: readonly string[]): boolean {
  return Object.keys(value).every((name) => allowed.includes(name));
}

/** An object with a `$` member is always read as a binding, valid or not. */
export function isBinding(value: unknown): value is Readonly<Record<string, unknown>> {
  return isRecord(value) && Object.keys(value).some((name) => name.startsWith('$'));
}

export interface BindingRef {
  readonly kind: 'route' | 'state' | 'source';
  readonly name: string;
  /** The pointer of the binding that holds this reference. */
  readonly pointer: string;
}

/** The references of one binding, formula inputs and message values included. */
export function bindingRefs(binding: unknown, pointer = ''): BindingRef[] {
  if (!isRecord(binding)) {
    return [];
  }
  if (typeof binding.$route === 'string') {
    return [{ kind: 'route', name: binding.$route, pointer }];
  }
  if (typeof binding.$state === 'string') {
    return [{ kind: 'state', name: binding.$state, pointer }];
  }
  if (typeof binding.$source === 'string') {
    return [{ kind: 'source', name: binding.$source, pointer }];
  }
  const nested = isRecord(binding.values) ? binding.values : isRecord(binding.inputs) ? binding.inputs : {};
  const member = isRecord(binding.values) ? 'values' : 'inputs';
  return Object.entries(nested).flatMap(([name, inner]) => bindingRefs(inner, `${pointer}/${member}/${name}`));
}

/**
 * Every value held in a source's input: a record's `id`, a query's or an aggregate's filter values
 * (and an aggregate's `timeBucket`, kn-dev spec p2/43 R9), a metric's filter values, range and
 * `timeBucket` (kn-dev spec p8/09 R18), or a module route's `params` and `query` (kn-dev spec p4/16
 * G1).
 */
export function sourceInputs(source: unknown): readonly { readonly value: unknown; readonly pointer: string }[] {
  if (!isRecord(source)) {
    return [];
  }
  if (source.kind === 'record') {
    return [{ value: source.id, pointer: '/id' }];
  }
  if (source.kind === 'module-route') {
    const params = Array.isArray(source.params) ? source.params : [];
    const query = isRecord(source.query) ? source.query : {};
    return [
      ...params.map((value, index) => ({ value, pointer: `/params/${index}` })),
      ...Object.entries(query).map(([name, value]) => ({ value, pointer: `/query/${name}` })),
    ];
  }
  const filters = Object.entries(isRecord(source.filter) ? source.filter : {}).flatMap(([field, operations]) =>
    Object.entries(isRecord(operations) ? operations : {}).map(([operator, value]) => ({
      value,
      pointer: `/filter/${field}/${operator}`,
    })),
  );
  // A metric's range members and `timeBucket` may be bound too (kn-dev spec p8/09 R18).
  if (source.kind === 'metric') {
    return [
      ...filters,
      ...METRIC_INPUTS.filter((member) => source[member] !== undefined).map((member) => ({
        value: source[member],
        pointer: `/${member}`,
      })),
    ];
  }
  // An aggregate's `timeBucket` may be bound too (kn-dev spec p2/43 R9).
  return source.kind === 'aggregate' && source.timeBucket !== undefined
    ? [...filters, { value: source.timeBucket, pointer: '/timeBucket' }]
    : filters;
}

/** A `metric` source's bindable members besides `filter/*` (kn-dev spec p8/09 R18). */
const METRIC_INPUTS = ['rangePreset', 'rangeFrom', 'rangeTo', 'timeBucket'] as const;

/** The source names a source's input depends on. */
export function sourceDependencies(source: unknown): string[] {
  return sourceInputs(source)
    .filter(({ value }) => isBinding(value))
    .flatMap(({ value }) => bindingRefs(value))
    .filter((ref) => ref.kind === 'source')
    .map((ref) => ref.name);
}

/** `null` for a cycle, else the names in dependency order. */
export function sourceOrder(sources: Readonly<Record<string, unknown>>): string[] | null {
  const order: string[] = [];
  const marks = new Map<string, 'open' | 'done'>();
  function visit(name: string): boolean {
    const mark = marks.get(name);
    if (mark !== undefined) {
      return mark === 'done';
    }
    marks.set(name, 'open');
    for (const dependency of sourceDependencies(sources[name])) {
      if (Object.hasOwn(sources, dependency) && !visit(dependency)) {
        return false;
      }
    }
    marks.set(name, 'done');
    order.push(name);
    return true;
  }
  return Object.keys(sources).every(visit) ? order : null;
}

interface Scope {
  readonly state: Readonly<Record<string, unknown>>;
  readonly sources: Readonly<Record<string, unknown>>;
  /** The definition is a report's layout: the only place a `report` source stands (spec p11/02 R41). */
  readonly report?: boolean;
}

function plainBindingProblems(binding: unknown, pointer: string, scope: Scope, depth: number): ViewProblem[] {
  if (isRecord(binding) && typeof binding.$formula === 'string') {
    return [{ code: 'VIEW_BINDING_UNKNOWN', pointer }];
  }
  return bindingProblems(binding, pointer, scope, depth);
}

/** What is wrong with one binding: its form, its path and its references. */
function bindingProblems(binding: unknown, pointer: string, scope: Scope, depth = 0): ViewProblem[] {
  const unknown: ViewProblem[] = [{ code: 'VIEW_BINDING_UNKNOWN', pointer }];
  if (!isRecord(binding) || depth > 2) {
    return unknown;
  }
  if ('$route' in binding) {
    return onlyMembers(binding, ['$route']) && isName(binding.$route) ? [] : unknown;
  }
  if ('$state' in binding) {
    if (!onlyMembers(binding, ['$state']) || !isName(binding.$state)) {
      return unknown;
    }
    return Object.hasOwn(scope.state, binding.$state) ? [] : [{ code: 'VIEW_STATE_UNRESOLVED', pointer }];
  }
  if ('$source' in binding) {
    if (!onlyMembers(binding, ['$source', 'path']) || !isName(binding.$source) || !Array.isArray(binding.path)) {
      return unknown;
    }
    const segments = binding.path.flatMap((segment: unknown, index: number): ViewProblem[] => {
      const valid =
        (Number.isSafeInteger(segment) && (segment as number) >= 0) ||
        (typeof segment === 'string' &&
          segment.length >= 1 &&
          segment.length <= 100 &&
          !FORBIDDEN_NAMES.has(segment) &&
          // `relationships` is `referenceIdProblems`' to admit or refuse, by its place (p8/20 R4).
          (segment === RELATIONSHIPS || !RESERVED.has(segment)));
      return valid ? [] : [{ code: 'VIEW_BINDING_UNKNOWN', pointer: `${pointer}/path/${index}` }];
    });
    if (!Object.hasOwn(scope.sources, binding.$source)) {
      return [...segments, { code: 'VIEW_SOURCE_UNRESOLVED', pointer }];
    }
    const source = scope.sources[binding.$source];
    return segments.length === 0 && isRecord(source) ? resultShapeProblems(binding.path, source, pointer) : segments;
  }
  if ('$message' in binding) {
    if (
      !onlyMembers(binding, ['$message', 'values']) ||
      typeof binding.$message !== 'string' ||
      binding.$message.length > 120 ||
      !MESSAGE_KEY.test(binding.$message)
    ) {
      return unknown;
    }
    return mapProblems(binding.values, `${pointer}/values`, scope, depth);
  }
  if ('$formula' in binding) {
    if (!onlyMembers(binding, ['$formula', 'inputs']) || typeof binding.$formula !== 'string') {
      return unknown;
    }
    return mapProblems(binding.inputs, `${pointer}/inputs`, scope, depth);
  }
  return unknown;
}

/** JSON:API 1.1's top-level members, and `error` (the read's error). */
const TOP_LEVEL = new Set(['data', 'included', 'links', 'meta', 'error']);
/** A resource object's members. */
const RESOURCE_MEMBERS = new Set(['type', 'id', 'attributes', 'relationships', 'links', 'meta']);

const RELATIONSHIPS = 'relationships';

/**
 * Kn-dev spec p8/20 R1-R3, as Core's `reference_id` reports it: the one place a path may name
 * `relationships`, a to-one reference's id (or type) in a `record` or `query` source's record;
 * `null` when the path names no relationship. Whether the name is a reference field of the
 * collection is the server's check (`serverOnly` in the corpus).
 */
function referenceIdProblems(
  path: readonly unknown[],
  source: Readonly<Record<string, unknown>>,
  pointer: string,
): ViewProblem[] | null {
  const at = path.indexOf(RELATIONSHIPS);
  if (at < 0) {
    return null;
  }
  const refuse = (index: number): ViewProblem[] => [
    { code: 'VIEW_SOURCE_PATH_INVALID', pointer: `${pointer}/path/${index}` },
  ];
  const placed =
    path[0] === 'data' &&
    ((source.kind === 'record' && at === 1) || (source.kind === 'query' && at === 2 && typeof path[1] === 'number'));
  if (!placed) {
    return refuse(at);
  }
  const [field, data, member] = path.slice(at + 1);
  if (field === undefined) {
    return [];
  }
  if (typeof field !== 'string' || field === RELATIONSHIPS) {
    return refuse(at + 1);
  }
  if (data !== undefined && data !== 'data') {
    return refuse(at + 2);
  }
  if (member !== undefined && member !== 'id' && member !== 'type') {
    return refuse(at + 3);
  }
  if (path.length > at + 4) {
    return refuse(at + 4);
  }
  const select = Array.isArray(source.select) ? source.select : [];
  return select.length === 0 || select.includes(field) ? [] : refuse(at + 1);
}

/**
 * Kn-dev spec p8/11 R1, as Core's `result_shape` reports it: a source binding's path starts at
 * the whole result, whose shape a `record`, `query`, `aggregate`, `metric` or `report` source fixes. Whether
 * an attribute is a field of the collection is the server's check (`serverOnly` in the corpus).
 */
function resultShapeProblems(
  path: readonly unknown[],
  source: Readonly<Record<string, unknown>>,
  pointer: string,
): ViewProblem[] {
  const reference = referenceIdProblems(path, source, pointer);
  if (reference !== null) {
    return reference;
  }
  const { kind } = source;
  // Kn-dev spec p11/02 R41: a dataset in block form is `{rows, total}`.
  if (kind === 'report') {
    const [first] = path;
    return first === undefined || first === 'rows' || first === 'total'
      ? []
      : [{ code: 'VIEW_SOURCE_PATH_INVALID', pointer: `${pointer}/path/0` }];
  }
  if (kind !== 'record' && kind !== 'query' && kind !== 'aggregate' && kind !== 'metric') {
    return [];
  }
  const at = (index: number): ViewProblem[] => [
    { code: 'VIEW_SOURCE_PATH_INVALID', pointer: `${pointer}/path/${index}` },
  ];
  const [first] = path;
  if (first === undefined) {
    return [];
  }
  if (typeof first !== 'string' || !TOP_LEVEL.has(first)) {
    return at(0);
  }
  if (first !== 'data') {
    return [];
  }
  let member = 1;
  if (kind === 'query') {
    if (path.length < 2) {
      return [];
    }
    if (typeof path[1] !== 'number') {
      return at(1);
    }
    member = 2;
  }
  if (path.length <= member) {
    return [];
  }
  const segment = path[member];
  return typeof segment === 'string' && RESOURCE_MEMBERS.has(segment) ? [] : at(member);
}

function mapProblems(map: unknown, pointer: string, scope: Scope, depth: number): ViewProblem[] {
  if (map === undefined) {
    return [];
  }
  if (!isRecord(map)) {
    return [{ code: 'VIEW_BINDING_UNKNOWN', pointer }];
  }
  return Object.entries(map).flatMap(([name, inner]) =>
    isName(name)
      ? plainBindingProblems(inner, `${pointer}/${name}`, scope, depth + 1)
      : [{ code: 'VIEW_BINDING_UNKNOWN', pointer: `${pointer}/${name}` }],
  );
}

/** The closed state dialect (spec p2/29 → Typed local state). */
function stateSchemaProblems(schema: unknown, pointer: string, depth = 0): ViewProblem[] {
  const refuse = (at: string): ViewProblem[] => [{ code: 'VIEW_STATE_SCHEMA', pointer: at }];
  if (!isRecord(schema) || depth > MAX_WALK_DEPTH) {
    return refuse(pointer);
  }
  const extra = Object.keys(schema).find((name) => !STATE_KEYWORDS.has(name));
  if (extra !== undefined) {
    return refuse(`${pointer}/${extra}`);
  }
  const type = schema.type;
  const types = Array.isArray(type) ? type : [type];
  const concrete = types.filter((name) => name !== 'null');
  if (
    !types.every((name) => typeof name === 'string' && STATE_TYPES.has(name)) ||
    types.length > 2 ||
    (types.length === 2 && concrete.length !== 1)
  ) {
    return refuse(`${pointer}/type`);
  }
  const problems: ViewProblem[] = [];
  const kind = concrete[0];
  if (kind === 'string' && typeof schema.maxLength !== 'number') {
    problems.push(...refuse(`${pointer}/maxLength`));
  }
  if (kind === 'integer') {
    for (const bound of ['minimum', 'maximum']) {
      const value = schema[bound];
      if (typeof value !== 'number' || !Number.isSafeInteger(value) || Math.abs(value) > MAX_SAFE) {
        problems.push(...refuse(`${pointer}/${bound}`));
      }
    }
  }
  if (kind === 'array') {
    if (typeof schema.maxItems !== 'number') {
      problems.push(...refuse(`${pointer}/maxItems`));
    }
    problems.push(...stateSchemaProblems(schema.items, `${pointer}/items`, depth + 1));
  }
  if (kind === 'object') {
    if (!isRecord(schema.properties)) {
      return [...problems, ...refuse(`${pointer}/properties`)];
    }
    if (schema.additionalProperties !== false) {
      problems.push(...refuse(`${pointer}/additionalProperties`));
    }
    for (const [name, inner] of Object.entries(schema.properties)) {
      if (!isField(name) || FORBIDDEN_NAMES.has(name)) {
        problems.push(...refuse(`${pointer}/properties/${name}`));
      } else {
        problems.push(...stateSchemaProblems(inner, `${pointer}/properties/${name}`, depth + 1));
      }
    }
    if (schema.required !== undefined) {
      const declared = schema.properties;
      if (!Array.isArray(schema.required) || schema.required.some((name) => !Object.hasOwn(declared, String(name)))) {
        problems.push(...refuse(`${pointer}/required`));
      }
    }
  }
  if (schema.pattern !== undefined) {
    try {
      new RegExp(String(schema.pattern), 'u');
    } catch {
      problems.push(...refuse(`${pointer}/pattern`));
    }
  }
  return problems;
}

function stateProblems(state: Readonly<Record<string, unknown>>): ViewProblem[] {
  return Object.entries(state).flatMap(([name, entry]): ViewProblem[] => {
    const pointer = `/state/${name}`;
    if (!isName(name)) {
      return [{ code: 'VIEW_INVALID', pointer }];
    }
    if (
      !isRecord(entry) ||
      !onlyMembers(entry, ['schema', 'default']) ||
      !('schema' in entry) ||
      !('default' in entry)
    ) {
      return [{ code: 'VIEW_STATE_SCHEMA', pointer }];
    }
    const schema = stateSchemaProblems(entry.schema, `${pointer}/schema`);
    if (schema.length > 0) {
      return schema;
    }
    const problem = valueProblem(entry.schema as ValueSchema, entry.default);
    return problem === null ? [] : [{ code: 'VIEW_STATE_DEFAULT', pointer: `${pointer}/default${problem}` }];
  });
}

/** The members of a `query` or `record` source. */
function recordSourceProblems(source: Readonly<Record<string, unknown>>, pointer: string): ViewProblem[] {
  const problems: ViewProblem[] = [];
  const invalid = (at: string): void => {
    problems.push({ code: 'VIEW_SOURCE_INVALID', pointer: at });
  };
  const members =
    source.kind === 'query'
      ? ['kind', 'collection', 'select', 'filter', 'sort', 'pageSize', 'activation', 'include']
      : ['kind', 'collection', 'id', 'select', 'activation'];
  if (!onlyMembers(source, members)) {
    invalid(pointer);
  }
  if (!isCollection(source.collection)) {
    invalid(`${pointer}/collection`);
  }
  if (!Array.isArray(source.select) || source.select.length > 100 || !source.select.every(isField)) {
    invalid(`${pointer}/select`);
  }
  if (source.activation !== undefined && source.activation !== 'control' && source.activation !== 'consumer') {
    invalid(`${pointer}/activation`);
  }
  if (source.kind === 'query') {
    if (
      !Number.isSafeInteger(source.pageSize) ||
      (source.pageSize as number) < 1 ||
      (source.pageSize as number) > 1000
    ) {
      invalid(`${pointer}/pageSize`);
    }
    if (source.sort !== undefined && !(Array.isArray(source.sort) && source.sort.length <= 8)) {
      invalid(`${pointer}/sort`);
    }
    if (source.filter !== undefined && !isRecord(source.filter)) {
      invalid(`${pointer}/filter`);
    }
    for (const [field, operations] of Object.entries(isRecord(source.filter) ? source.filter : {})) {
      if (!isField(field) || !isRecord(operations) || Object.keys(operations).length === 0) {
        invalid(`${pointer}/filter/${field}`);
      }
    }
    if (source.include !== undefined) {
      problems.push(...includeProblems(source, `${pointer}/include`));
    }
  } else if (
    !(typeof source.id === 'string' && source.id.length >= 1 && source.id.length <= 100) &&
    !isBinding(source.id)
  ) {
    invalid(`${pointer}/id`);
  }
  return problems;
}

/**
 * Kn-dev spec p8/15 R28, as Core's `check_include` reports it: a query source's `include` is 1 to
 * 5 distinct field names, each in a non-empty `select` (`VIEW_SOURCE_INVALID` at `/include/<i>`).
 * Whether each is a reference field of the collection is the server's check (`serverOnly` in the
 * corpus).
 */
function includeProblems(source: Readonly<Record<string, unknown>>, pointer: string): ViewProblem[] {
  const include = source.include;
  if (
    !Array.isArray(include) ||
    include.length < 1 ||
    include.length > 5 ||
    !include.every(isField) ||
    new Set(include).size !== include.length
  ) {
    return [{ code: 'VIEW_SOURCE_INVALID', pointer }];
  }
  const selected = Array.isArray(source.select) ? source.select : [];
  return include.flatMap((name, index): ViewProblem[] =>
    selected.length > 0 && !selected.includes(name)
      ? [{ code: 'VIEW_SOURCE_INVALID', pointer: `${pointer}/${index}` }]
      : [],
  );
}

/** `timeBucket`'s units (kn-dev spec p2/43 R1, R6). */
export const TIME_BUCKETS = ['minute', 'hour', 'day', 'week', 'month', 'quarter', 'year', 'auto'] as const;
const AGGREGATE_MEMBERS = [
  'kind',
  'collection',
  'groupBy',
  'timeBucket',
  'sumOf',
  'avgOf',
  'minOf',
  'maxOf',
  'filter',
  'activation',
];
const MEASURES = ['sumOf', 'avgOf', 'minOf', 'maxOf'] as const;

/**
 * The shape of an `aggregate` source (kn-dev spec p2/43 R9, R11), each problem at its member.
 * Whether the collection and fields resolve, and their types, is the server's check.
 */
function aggregateProblems(source: Readonly<Record<string, unknown>>, pointer: string): ViewProblem[] {
  const problems: ViewProblem[] = [];
  const invalid = (at: string): void => {
    problems.push({ code: 'VIEW_SOURCE_INVALID', pointer: at });
  };
  for (const member of Object.keys(source)) {
    if (!AGGREGATE_MEMBERS.includes(member)) {
      invalid(`${pointer}/${member}`);
    }
  }
  if (!isCollection(source.collection)) {
    invalid(`${pointer}/collection`);
  }
  const fields = (value: unknown, max: number): boolean =>
    Array.isArray(value) && value.length >= 1 && value.length <= max && value.every(isField);
  if (source.groupBy !== undefined && !fields(source.groupBy, 5)) {
    invalid(`${pointer}/groupBy`);
  }
  for (const measure of MEASURES) {
    if (source[measure] !== undefined && !fields(source[measure], 20)) {
      invalid(`${pointer}/${measure}`);
    }
  }
  if (
    source.timeBucket !== undefined &&
    !isBinding(source.timeBucket) &&
    !(TIME_BUCKETS as readonly unknown[]).includes(source.timeBucket)
  ) {
    invalid(`${pointer}/timeBucket`);
  }
  if (source.activation !== undefined && source.activation !== 'control' && source.activation !== 'consumer') {
    invalid(`${pointer}/activation`);
  }
  if (source.filter !== undefined && !isRecord(source.filter)) {
    invalid(`${pointer}/filter`);
  }
  for (const [field, operations] of Object.entries(isRecord(source.filter) ? source.filter : {})) {
    if (!isField(field) || !isRecord(operations) || Object.keys(operations).length === 0) {
      invalid(`${pointer}/filter/${field}`);
    }
  }
  // Kn-dev spec p8/11 R3: a literal or bound `timeBucket` reads a bounded range of the first
  // `groupBy` field.
  const bucketed = isBinding(source.timeBucket) || (TIME_BUCKETS as readonly unknown[]).includes(source.timeBucket);
  const first = Array.isArray(source.groupBy) && fields(source.groupBy, 5) ? source.groupBy[0] : undefined;
  if (bucketed && typeof first === 'string') {
    const range = isRecord(source.filter) ? source.filter[first] : undefined;
    const has = (names: readonly string[]): boolean =>
      isRecord(range) && names.some((name) => Object.hasOwn(range, name));
    if (!has(['gte', 'gt']) || !has(['lt', 'lte'])) {
      invalid(source.filter === undefined ? pointer : `${pointer}/filter`);
    }
  }
  return problems;
}

const METRIC_NAME = /^[a-z][a-z0-9_-]{0,99}$/;
const METRIC_MEMBERS = [
  'kind',
  'metric',
  'rangePreset',
  'rangeFrom',
  'rangeTo',
  'timeBucket',
  'groupBy',
  'filter',
  'compareTo',
  'activation',
];

/**
 * The shape of a `metric` source (kn-dev spec p8/09 R18), each problem at its member, as Core's
 * validator reports it. Whether the metric exists and declares the dimensions named is the
 * server's check (`serverOnly` in the corpus): the client answers every well-formed name as a
 * metric with any dimensions.
 */
function metricProblems(source: Readonly<Record<string, unknown>>, pointer: string): ViewProblem[] {
  const problems: ViewProblem[] = [];
  const invalid = (at: string): void => {
    problems.push({ code: 'VIEW_SOURCE_INVALID', pointer: at });
  };
  for (const member of Object.keys(source)) {
    if (!METRIC_MEMBERS.includes(member)) {
      invalid(`${pointer}/${member}`);
    }
  }
  if (typeof source.metric !== 'string' || !METRIC_NAME.test(source.metric)) {
    invalid(`${pointer}/metric`);
  }
  for (const member of ['rangePreset', 'rangeFrom', 'rangeTo'] as const) {
    const value = source[member];
    if (
      value !== undefined &&
      !isBinding(value) &&
      !(typeof value === 'string' && value.length >= 1 && value.length <= 64)
    ) {
      invalid(`${pointer}/${member}`);
    }
  }
  if (
    source.timeBucket !== undefined &&
    !isBinding(source.timeBucket) &&
    !(TIME_BUCKETS as readonly unknown[]).includes(source.timeBucket)
  ) {
    invalid(`${pointer}/timeBucket`);
  }
  if (
    source.groupBy !== undefined &&
    !(
      Array.isArray(source.groupBy) &&
      source.groupBy.length <= 5 &&
      source.groupBy.every(isField) &&
      new Set(source.groupBy).size === source.groupBy.length
    )
  ) {
    invalid(`${pointer}/groupBy`);
  }
  if (source.compareTo !== undefined && source.compareTo !== 'previous' && source.compareTo !== 'previous-year') {
    invalid(`${pointer}/compareTo`);
  }
  if (source.activation !== undefined && source.activation !== 'control' && source.activation !== 'consumer') {
    invalid(`${pointer}/activation`);
  }
  if (source.filter !== undefined && !isRecord(source.filter)) {
    invalid(`${pointer}/filter`);
  }
  for (const [field, operations] of Object.entries(isRecord(source.filter) ? source.filter : {})) {
    if (!isField(field) || !isRecord(operations) || Object.keys(operations).length === 0) {
      invalid(`${pointer}/filter/${field}`);
    }
  }
  return problems;
}

const MODULE_ID = /^[a-z][a-z0-9-]{1,62}$/;
const ROUTE_KEY = /^[a-z][a-z0-9-]{0,55}$/;
const MODULE_ROUTE_MEMBERS = ['kind', 'module', 'route', 'params', 'query', 'pageSize', 'activation'];

/**
 * The shape of a `module-route` source (kn-dev spec p4/16 G1), each problem at its member, as
 * Core's validator reports it. Whether the tenant serves the route is the server's check.
 */
function moduleRouteProblems(source: Readonly<Record<string, unknown>>, pointer: string): ViewProblem[] {
  const problems: ViewProblem[] = [];
  const invalid = (at: string): void => {
    problems.push({ code: 'VIEW_SOURCE_INVALID', pointer: at });
  };
  for (const member of Object.keys(source)) {
    if (!MODULE_ROUTE_MEMBERS.includes(member)) {
      invalid(`${pointer}/${member}`);
    }
  }
  if (typeof source.module !== 'string' || !MODULE_ID.test(source.module)) {
    invalid(`${pointer}/module`);
  }
  if (typeof source.route !== 'string' || !ROUTE_KEY.test(source.route)) {
    invalid(`${pointer}/route`);
  }
  if (source.activation !== undefined && source.activation !== 'control' && source.activation !== 'consumer') {
    invalid(`${pointer}/activation`);
  }
  if (
    source.pageSize !== undefined &&
    (!Number.isSafeInteger(source.pageSize) || (source.pageSize as number) < 1 || (source.pageSize as number) > 1000)
  ) {
    invalid(`${pointer}/pageSize`);
  }
  if (source.params !== undefined && !(Array.isArray(source.params) && source.params.length <= 8)) {
    invalid(`${pointer}/params`);
  }
  if (source.query !== undefined && !(isRecord(source.query) && Object.keys(source.query).length <= 16)) {
    invalid(`${pointer}/query`);
  }
  for (const name of Object.keys(isRecord(source.query) ? source.query : {})) {
    if (!isQueryName(name)) {
      invalid(`${pointer}/query/${name}`);
    }
  }
  return problems;
}

const DATASET_KEY = /^[a-z][A-Za-z0-9_]{0,39}$/;

/** The shape of a `report` source (kn-dev spec p11/02 R41): one dataset, by its key. */
function reportProblems(source: Readonly<Record<string, unknown>>, pointer: string): ViewProblem[] {
  const wrong = Object.keys(source).filter((member) => member !== 'kind' && member !== 'dataset');
  if (typeof source.dataset !== 'string' || !DATASET_KEY.test(source.dataset)) {
    wrong.push('dataset');
  }
  return wrong.map((member) => ({ code: 'VIEW_SOURCE_INVALID', pointer: `${pointer}/${member}` }));
}

function sourceProblems(sources: Readonly<Record<string, unknown>>, scope: Scope): ViewProblem[] {
  const problems: ViewProblem[] = [];
  for (const [name, source] of Object.entries(sources)) {
    const pointer = `/sources/${name}`;
    const invalid = (at: string): void => {
      problems.push({ code: 'VIEW_SOURCE_INVALID', pointer: at });
    };
    if (!isName(name) || !isRecord(source)) {
      invalid(pointer);
      continue;
    }
    if (source.kind === 'module-route') {
      problems.push(...moduleRouteProblems(source, pointer));
    } else if (source.kind === 'aggregate') {
      problems.push(...aggregateProblems(source, pointer));
    } else if (source.kind === 'metric') {
      problems.push(...metricProblems(source, pointer));
    } else if (source.kind === 'report' && scope.report === true) {
      problems.push(...reportProblems(source, pointer));
    } else if (source.kind !== 'query' && source.kind !== 'record') {
      invalid(`${pointer}/kind`);
      continue;
    } else {
      problems.push(...recordSourceProblems(source, pointer));
    }
    for (const { value, pointer: at } of sourceInputs(source)) {
      if (isBinding(value)) {
        problems.push(...bindingProblems(value, `${pointer}${at}`, scope));
        const consumer = bindingRefs(value, `${pointer}${at}`).find(
          (ref) => ref.kind === 'source' && Object.hasOwn(sources, ref.name) && !isControl(sources[ref.name]),
        );
        if (isControl(source) && consumer !== undefined) {
          problems.push({ code: 'VIEW_CONTROL_DEPENDENCY', pointer: `${pointer}${at}` });
        }
      } else if (Array.isArray(value) && at.startsWith('/filter/')) {
        problems.push(...listOperandProblems(at.slice(at.lastIndexOf('/') + 1), value, `${pointer}${at}`));
      } else if (isRecord(value) || Array.isArray(value)) {
        invalid(`${pointer}${at}`);
      }
    }
  }
  if (sourceOrder(sources) === null) {
    problems.push({ code: 'VIEW_SOURCE_CYCLE', pointer: '/sources' });
  }
  return problems;
}

/** The most items of a literal list operand (kn-dev spec p8/18 R1). */
const MAX_LIST_OPERAND = 500;

/**
 * A literal array operand (kn-dev spec p8/18 R1, R2; core-views `check_list_operand`): only `in`,
 * `containsAny` and `containsAll` take one, of 1 to 500 strings, numbers or booleans, and an `in`
 * item holds no comma, since the wire form joins the items with commas.
 */
function listOperandProblems(operator: string, items: readonly unknown[], pointer: string): ViewProblem[] {
  if (operator !== 'in' && operator !== 'containsAny' && operator !== 'containsAll') {
    return [{ code: 'VIEW_SOURCE_INVALID', pointer }];
  }
  if (items.length === 0 || items.length > MAX_LIST_OPERAND) {
    return [{ code: 'VIEW_SOURCE_INVALID', pointer }];
  }
  return items.flatMap((item, index) => {
    const scalar = typeof item === 'string' || typeof item === 'number' || typeof item === 'boolean';
    const comma = operator === 'in' && typeof item === 'string' && item.includes(',');
    return scalar && !comma ? [] : [{ code: 'VIEW_SOURCE_INVALID', pointer: `${pointer}/${index}` }];
  });
}

export function isControl(source: unknown): boolean {
  return isRecord(source) && source.activation === 'control';
}

function literalOrBinding(value: unknown, pointer: string, scope: Scope): ViewProblem[] {
  return isBinding(value) ? bindingProblems(value, pointer, scope) : [];
}

function isFlowLaunch(action: Readonly<Record<string, unknown>>): boolean {
  return action.adapter === 'flow' && action.operation === 'flow.launch';
}

/**
 * `flow.launch` names its flow literally (kn-dev spec p3/12 C13): a missing or bound `flow` is
 * `VIEW_ACTION_INVALID` at `input/flow`. Whether the name resolves is the server's check
 * (`VIEW_ACTION_UNRESOLVED`); the runtime's read fails closed on an unknown one.
 */
function flowLaunchProblems(action: Readonly<Record<string, unknown>>, pointer: string): ViewProblem[] {
  if (!isFlowLaunch(action)) {
    return [];
  }
  const flow = isRecord(action.input) ? action.input.flow : undefined;
  return typeof flow === 'string' && flow !== ''
    ? []
    : [{ code: 'VIEW_ACTION_INVALID', pointer: `${pointer}/input/flow` }];
}

/** Each action kind's required members (kn-core `core-views` `check_action`). */
const REQUIRED_MEMBERS: Readonly<Record<string, readonly string[]>> = {
  navigate: ['routeId'],
  setState: ['name', 'value'],
  openDialog: ['nodeId'],
  closeDialog: ['nodeId'],
  submitForm: ['nodeId'],
  toast: ['message', 'severity'],
  invoke: ['adapter', 'operation'],
};

function actionProblems(
  actions: Readonly<Record<string, unknown>>,
  scope: Scope,
  nodeIds: ReadonlySet<string>,
): ViewProblem[] {
  const problems: ViewProblem[] = [];
  for (const [name, action] of Object.entries(actions)) {
    const pointer = `/actions/${name}`;
    const invalid = (): void => {
      problems.push({ code: 'VIEW_ACTION_INVALID', pointer });
    };
    if (!isName(name) || !isRecord(action)) {
      invalid();
      continue;
    }
    // Kn-dev spec p8/17 R3, as kn-core's: each missing required member at its own pointer.
    const missing = (REQUIRED_MEMBERS[String(action.kind)] ?? []).filter((member) => !Object.hasOwn(action, member));
    if (missing.length > 0) {
      problems.push(...missing.map((member) => ({ code: 'VIEW_ACTION_INVALID', pointer: `${pointer}/${member}` })));
      continue;
    }
    switch (action.kind) {
      case 'navigate':
        if (
          !onlyMembers(action, ['kind', 'routeId', 'params']) ||
          typeof action.routeId !== 'string' ||
          !KEY.test(action.routeId)
        ) {
          invalid();
        }
        for (const [param, value] of Object.entries(isRecord(action.params) ? action.params : {})) {
          problems.push(...literalOrBinding(value, `${pointer}/params/${param}`, scope));
        }
        break;
      case 'setState': {
        if (!onlyMembers(action, ['kind', 'name', 'value']) || !isName(action.name) || !('value' in action)) {
          invalid();
          break;
        }
        const entry = Object.hasOwn(scope.state, action.name) ? scope.state[action.name] : undefined;
        if (!isRecord(entry)) {
          problems.push({ code: 'VIEW_STATE_UNRESOLVED', pointer: `${pointer}/name` });
        } else if (isBinding(action.value)) {
          problems.push(...bindingProblems(action.value, `${pointer}/value`, scope));
        } else if (isRecord(entry.schema) && valueProblem(entry.schema as ValueSchema, action.value) !== null) {
          problems.push({ code: 'VIEW_STATE_ASSIGNMENT', pointer: `${pointer}/value` });
        }
        break;
      }
      case 'openDialog':
      case 'closeDialog':
      case 'submitForm':
        if (!onlyMembers(action, ['kind', 'nodeId']) || typeof action.nodeId !== 'string') {
          invalid();
        } else if (!nodeIds.has(action.nodeId)) {
          problems.push({ code: 'VIEW_ACTION_UNRESOLVED', pointer: `${pointer}/nodeId` });
        }
        break;
      case 'toast':
        if (
          !onlyMembers(action, ['kind', 'message', 'severity']) ||
          !['info', 'success', 'warning', 'error'].includes(String(action.severity))
        ) {
          invalid();
        }
        problems.push(...literalOrBinding(action.message, `${pointer}/message`, scope));
        break;
      case 'invoke':
        if (
          !onlyMembers(action, ['kind', 'adapter', 'operation', 'input']) ||
          !['module', 'service', 'flow'].includes(String(action.adapter)) ||
          typeof action.operation !== 'string' ||
          !KEY.test(action.operation)
        ) {
          invalid();
        }
        problems.push(...flowLaunchProblems(action, pointer));
        for (const [input, value] of Object.entries(isRecord(action.input) ? action.input : {})) {
          if (!(isFlowLaunch(action) && input === 'flow')) {
            problems.push(...literalOrBinding(value, `${pointer}/input/${input}`, scope));
          }
        }
        break;
      default:
        invalid();
    }
  }
  return problems;
}

/** Each node with its pointer and depth; a node deeper than the walk bound is reported, not entered. */
export function* walkNodes(
  nodes: unknown,
  pointer = '/nodes',
  depth = 1,
): Generator<{ readonly node: unknown; readonly pointer: string; readonly depth: number }> {
  if (!Array.isArray(nodes)) {
    return;
  }
  for (const [index, node] of nodes.entries()) {
    const at = `${pointer}/${index}`;
    yield { node, pointer: at, depth };
    if (depth < MAX_WALK_DEPTH && isRecord(node) && isRecord(node.slots)) {
      for (const [slot, children] of Object.entries(node.slots)) {
        yield* walkNodes(children, `${at}/slots/${slot}`, depth + 1);
      }
    }
  }
}

function nodeProblems(definition: Readonly<Record<string, unknown>>, scope: Scope, seen: Set<string>): ViewProblem[] {
  const problems: ViewProblem[] = [];
  const actions = isRecord(definition.actions) ? definition.actions : {};
  for (const { node, pointer } of walkNodes(definition.nodes)) {
    if (!isRecord(node) || (node.kind !== 'component' && node.kind !== 'text')) {
      problems.push({ code: 'VIEW_INVALID', pointer: `${pointer}/kind` });
      continue;
    }
    const members =
      node.kind === 'component'
        ? ['kind', 'id', 'type', 'componentVersion', 'visible', 'visibleWhen', 'props', 'slots', 'events']
        : ['kind', 'id', 'visible', 'value'];
    if (!onlyMembers(node, members)) {
      // A condition on a text node is refused where it stands (kn-dev spec p8/24 R2).
      const at = node.kind === 'text' && node.visibleWhen !== undefined ? `${pointer}/visibleWhen` : pointer;
      problems.push({ code: 'VIEW_INVALID', pointer: at });
    }
    if (typeof node.id !== 'string' || !NODE_ID.test(node.id)) {
      problems.push({ code: 'VIEW_INVALID', pointer: `${pointer}/id` });
    } else if (seen.has(node.id)) {
      problems.push({ code: 'VIEW_NODE_DUPLICATE', pointer: `${pointer}/id` });
    } else {
      seen.add(node.id);
    }
    if (node.visible !== undefined && typeof node.visible !== 'boolean') {
      const at = `${pointer}/visible`;
      problems.push(...bindingProblems(node.visible, at, scope));
      const consumer = bindingRefs(node.visible, at).some(
        (ref) => ref.kind === 'source' && Object.hasOwn(scope.sources, ref.name) && !isControl(scope.sources[ref.name]),
      );
      if (consumer) {
        problems.push({ code: 'VIEW_VISIBILITY_SOURCE_MODE', pointer: at });
      }
    }
    if (
      node.kind === 'component' &&
      node.visibleWhen !== undefined &&
      (typeof node.visibleWhen !== 'string' || node.visibleWhen.trim() === '')
    ) {
      problems.push({ code: 'VIEW_INVALID', pointer: `${pointer}/visibleWhen` });
    }
    if (node.kind === 'text') {
      if (typeof node.value !== 'string') {
        problems.push(...bindingProblems(node.value, `${pointer}/value`, scope));
      }
      continue;
    }
    if (typeof node.type !== 'string' || !KEY.test(node.type)) {
      problems.push({ code: 'VIEW_INVALID', pointer: `${pointer}/type` });
    }
    if (typeof node.componentVersion !== 'string' || !VERSION.test(node.componentVersion)) {
      problems.push({ code: 'VIEW_INVALID', pointer: `${pointer}/componentVersion` });
    }
    if (!isRecord(node.props) || !isRecord(node.slots) || !isRecord(node.events)) {
      problems.push({ code: 'VIEW_INVALID', pointer });
      continue;
    }
    for (const [name, value] of Object.entries(node.props)) {
      if (!isName(name)) {
        problems.push({ code: 'VIEW_INVALID', pointer: `${pointer}/props/${name}` });
      }
      problems.push(...bindingsInProps(value, `${pointer}/props/${name}`, scope));
    }
    for (const [event, list] of Object.entries(node.events)) {
      if (!Array.isArray(list)) {
        problems.push({ code: 'VIEW_INVALID', pointer: `${pointer}/events/${event}` });
        continue;
      }
      for (const [index, action] of list.entries()) {
        if (typeof action !== 'string' || !Object.hasOwn(actions, action)) {
          problems.push({ code: 'VIEW_ACTION_UNRESOLVED', pointer: `${pointer}/events/${event}/${index}` });
        }
      }
    }
  }
  return problems;
}

function bindingsInProps(value: unknown, pointer: string, scope: Scope, depth = 0): ViewProblem[] {
  if (depth > MAX_WALK_DEPTH) {
    return [{ code: 'VIEW_INVALID', pointer }];
  }
  if (isRelativeToken(value)) {
    // Not a binding: the component contract decides where it may stand (contractProblems).
    return [];
  }
  if (isBinding(value)) {
    return bindingProblems(value, pointer, scope);
  }
  if (Array.isArray(value)) {
    return value.flatMap((item, index) => bindingsInProps(item, `${pointer}/${index}`, scope, depth + 1));
  }
  if (isRecord(value)) {
    return Object.entries(value).flatMap(([name, item]) =>
      FORBIDDEN_NAMES.has(name) || RESERVED.has(name)
        ? [{ code: 'VIEW_INVALID', pointer: `${pointer}/${name}` }]
        : bindingsInProps(item, `${pointer}/${name}`, scope, depth + 1),
    );
  }
  return [];
}

/**
 * What makes a definition unusable as a whole: its closed form, unique ids, typed state, sources,
 * actions and dependency graph. Any problem refuses the view: the runtime renders no half-valid
 * tree (spec p2/29 R6). `report`: the definition is a report's own layout (kn-dev spec p11/02 R41).
 */
export function structureProblems(definition: unknown, report = false): ViewProblem[] {
  if (!isRecord(definition)) {
    return [{ code: 'VIEW_INVALID', pointer: '' }];
  }
  if (definition.schemaVersion !== 1) {
    return [{ code: 'VIEW_CONTRACT_UNSUPPORTED', pointer: '/schemaVersion' }];
  }
  if (!onlyMembers(definition, ['schemaVersion', 'state', 'sources', 'actions', 'nodes'])) {
    return [{ code: 'VIEW_INVALID', pointer: '' }];
  }
  const { state, sources, actions, nodes } = definition;
  if (!isRecord(state) || !isRecord(sources) || !isRecord(actions) || !Array.isArray(nodes)) {
    return [{ code: 'VIEW_INVALID', pointer: '' }];
  }
  const scope: Scope = { state, sources, report };
  const ids = new Set<string>();
  const problems = nodeProblems(definition, scope, ids);
  return [
    ...problems,
    ...stateProblems(state),
    ...sourceProblems(sources, scope),
    ...actionProblems(actions, scope, ids),
  ];
}

function major(version: string): string {
  return version.split('.')[0] ?? '';
}

/** Whether a node of `componentVersion` may render with `contract` (spec p2/29 Q3: the same major only). */
export function compatible(contract: ViewComponentContract, componentVersion: unknown): boolean {
  return typeof componentVersion === 'string' && major(componentVersion) === major(contract.version);
}

function propBindingProblems(schema: ValueSchema, value: unknown, pointer: string): ViewProblem[] {
  if (isRelativeToken(value)) {
    // A literal, not a binding (kn-dev spec p3/12 D4, p8/18 R14): the prop's schema decides
    // (VIEW_PROP_INVALID).
    return [];
  }
  if (isBinding(value)) {
    return schema['x-kn-bindable'] === true ? [] : [{ code: 'VIEW_BINDING_POSITION', pointer }];
  }
  if (Array.isArray(value) && schema.items !== undefined) {
    const items = schema.items;
    return value.flatMap((item, index) => propBindingProblems(items, item, `${pointer}/${index}`));
  }
  if (isRecord(value)) {
    return Object.entries(value).flatMap(([name, member]) => {
      const inner =
        schema.properties?.[name] ?? (isRecord(schema.additionalProperties) ? schema.additionalProperties : null);
      return inner === null ? [] : propBindingProblems(inner as ValueSchema, member, `${pointer}/${name}`);
    });
  }
  return [];
}

/** A value with every binding removed: what can be checked before any binding resolves. */
function hasBinding(value: unknown): boolean {
  if (isRelativeToken(value)) {
    return false;
  }
  if (isBinding(value)) {
    return true;
  }
  if (Array.isArray(value)) {
    return value.some(hasBinding);
  }
  return isRecord(value) && Object.values(value).some(hasBinding);
}

/** What one node breaks of its component's contract: props, slots and events. */
export function contractProblems(
  node: Readonly<Record<string, unknown>>,
  contract: ViewComponentContract,
  pointer: string,
): ViewProblem[] {
  const problems: ViewProblem[] = [];
  const props = isRecord(node.props) ? node.props : {};
  const declared = contract.props.properties ?? {};
  for (const name of contract.props.required ?? []) {
    if (!Object.hasOwn(props, name)) {
      problems.push({ code: 'VIEW_PROP_REQUIRED', pointer: `${pointer}/props/${name}` });
    }
  }
  for (const [name, value] of Object.entries(props)) {
    const at = `${pointer}/props/${name}`;
    const schema = Object.hasOwn(declared, name) ? declared[name] : undefined;
    if (schema === undefined) {
      problems.push({ code: 'VIEW_PROP_UNKNOWN', pointer: at });
      continue;
    }
    const bindings = propBindingProblems(schema, value, at);
    problems.push(...bindings);
    // At the value that fails, as Core reports it (`/props/presets/1`).
    const invalid = bindings.length === 0 && !hasBinding(value) ? valueProblem(schema, value, at) : null;
    if (invalid !== null) {
      problems.push({ code: 'VIEW_PROP_INVALID', pointer: invalid });
    }
  }
  const slots = isRecord(node.slots) ? node.slots : {};
  for (const [name, children] of Object.entries(slots)) {
    const slot = contract.slots.find((item) => item.name === name);
    if (slot === undefined) {
      problems.push({ code: 'VIEW_SLOT_UNKNOWN', pointer: `${pointer}/slots/${name}` });
    } else {
      if (!slot.multiple && Array.isArray(children) && children.length > 1) {
        problems.push({ code: 'VIEW_SLOT_INVALID', pointer: `${pointer}/slots/${name}` });
      }
      // Kn-dev spec p2/44 R3: a slot's `accepts` names the keys its nodes may have.
      const accepts = slot.accepts;
      if (accepts !== undefined && Array.isArray(children)) {
        children.forEach((child, index) => {
          const ok = isRecord(child) && child.kind === 'component' && typeof child.type === 'string';
          if (!ok || !accepts.includes(child.type as string)) {
            problems.push({ code: 'VIEW_SLOT_INVALID', pointer: `${pointer}/slots/${name}/${index}` });
          }
        });
      }
    }
  }
  for (const name of Object.keys(isRecord(node.events) ? node.events : {})) {
    if (!contract.events.includes(name)) {
      problems.push({ code: 'VIEW_EVENT_UNKNOWN', pointer: `${pointer}/events/${name}` });
    }
  }
  return problems;
}

/**
 * The concrete type of a state entry's schema: its one type other than `null`, or `null` when it
 * has none or more than one (kn-dev spec p6/06 C17).
 */
export function stateEntryType(entry: unknown): string | null {
  const schema = isRecord(entry) && isRecord(entry.schema) ? entry.schema : null;
  const type = schema?.type;
  const types: readonly unknown[] = Array.isArray(type) ? type : [type];
  const concrete = types.filter((name) => name !== 'null');
  return concrete.length === 1 && typeof concrete[0] === 'string' ? concrete[0] : null;
}

/**
 * Whether a state entry holds what an `x-kn-state` prop writes: its one concrete type, or for
 * `string-array` (kn-dev spec p2/44 R4) an `array` whose items are strings.
 */
function stateFits(entry: Readonly<Record<string, unknown>>, writes: unknown): boolean {
  if (writes !== 'string-array') {
    return stateEntryType(entry) === writes;
  }
  if (stateEntryType(entry) !== 'array' || !isRecord(entry.schema) || !isRecord(entry.schema.items)) {
    return false;
  }
  return stateEntryType({ schema: entry.schema.items }) === 'string';
}

/**
 * What a node's `x-kn-state` props break (kn-dev spec p6/06 C17): each literal names an entry of
 * the view's `state` (`VIEW_STATE_UNRESOLVED`) whose concrete type is the one the prop writes
 * (`VIEW_STATE_ASSIGNMENT`). Core's validator reports the same, at the same pointers.
 */
export function stateRefProblems(
  node: Readonly<Record<string, unknown>>,
  contract: ViewComponentContract,
  state: Readonly<Record<string, unknown>>,
  pointer: string,
): ViewProblem[] {
  const props = isRecord(node.props) ? node.props : {};
  const problems: ViewProblem[] = [];
  for (const [name, schema] of Object.entries(contract.props.properties ?? {})) {
    const writes = schema['x-kn-state'];
    const value = Object.hasOwn(props, name) ? props[name] : undefined;
    if (writes === undefined || typeof value !== 'string') {
      continue;
    }
    const at = `${pointer}/props/${name}`;
    const entry = Object.hasOwn(state, value) ? state[value] : undefined;
    if (!isRecord(entry)) {
      problems.push({ code: 'VIEW_STATE_UNRESOLVED', pointer: at });
    } else if (!stateFits(entry, writes)) {
      problems.push({ code: 'VIEW_STATE_ASSIGNMENT', pointer: at });
    }
  }
  return problems;
}

/**
 * Kn-dev spec p4/16 G2: a prop marked `x-kn-source` names a declared source
 * (`VIEW_SOURCE_UNRESOLVED`), as Core's `core-views` checks it.
 */
export function sourceRefProblems(
  node: Readonly<Record<string, unknown>>,
  contract: ViewComponentContract,
  sources: Readonly<Record<string, unknown>>,
  pointer: string,
): ViewProblem[] {
  const props = isRecord(node.props) ? node.props : {};
  return Object.entries(contract.props.properties ?? {}).flatMap(([name, schema]) => {
    const value = Object.hasOwn(props, name) ? props[name] : undefined;
    return schema['x-kn-source'] === true && typeof value === 'string' && !Object.hasOwn(sources, value)
      ? [{ code: 'VIEW_SOURCE_UNRESOLVED', pointer: `${pointer}/props/${name}` }]
      : [];
  });
}

/** The props of `node` marked `x-kn-source` that name a declared source: what it reads. */
export function sourceRefs(
  node: Readonly<Record<string, unknown>>,
  contract: ViewComponentContract,
  sources: Readonly<Record<string, unknown>>,
): string[] {
  const props = isRecord(node.props) ? node.props : {};
  return Object.entries(contract.props.properties ?? {}).flatMap(([name, schema]) => {
    const value = Object.hasOwn(props, name) ? props[name] : undefined;
    return schema['x-kn-source'] === true && typeof value === 'string' && Object.hasOwn(sources, value) ? [value] : [];
  });
}

/** The nodes of a report's page alone (kn-dev spec p11/02 R37, R41). */
const REPORT_NODES: ReadonlySet<string> = new Set(['kn.pivot', 'kn.report-page']);
/** The nodes that put a report on another page, so never on a report's own (kn-dev spec p11/07 R1). */
const REPORT_PLACES: ReadonlySet<string> = new Set(['kn.report', 'kn.record-reports', 'kn.home-reports']);

/**
 * Every node against the catalog, as the server's validator reports it. The runtime applies these
 * node by node instead (a placeholder or a node-local error, spec p2/29 R7): skew must not take a
 * page down. `report`: the definition is a report's own layout.
 */
export function catalogProblems(
  definition: unknown,
  contractOf: (key: string) => ViewComponentContract | undefined,
  report = false,
): ViewProblem[] {
  if (!isRecord(definition)) {
    return [];
  }
  const problems: ViewProblem[] = [];
  const initialized = new Set<string>();
  // The `kn.record-form` nodes seen so far (pre-order): a value input's `field` sits in one.
  const forms: string[] = [];
  // The `kn.record-detail` nodes seen so far: a record block shows the record of one (kn-dev spec
  // p8/11 R2).
  const details: string[] = [];
  // Every record block, for where a `visibleWhen` may stand (kn-dev spec p8/24 R3).
  const blocks: RecordBlock[] = [];
  // The `kn.drawer` nodes seen so far, and those with an `openState` by id (kn-dev spec p8/28 R3, R5).
  const drawers: string[] = [];
  const stateDrawers = new Set<string>();
  // Each `kn.record-pager`'s entry, and how many `kn.record-list`s write each (kn-dev spec p8/30 R2).
  const pagers: { entry: string; pointer: string }[] = [];
  const selecting = new Map<string, number>();
  for (const { node, pointer } of walkNodes(definition.nodes)) {
    if (!isRecord(node) || node.kind !== 'component' || typeof node.type !== 'string') {
      continue;
    }
    if (node.type === 'kn.drawer') {
      if (drawers.some((outer) => pointer.startsWith(outer))) {
        problems.push({ code: 'VIEW_DRAWER_NESTED', pointer: `${pointer}/type` });
      }
      drawers.push(`${pointer}/slots/`);
      const open = isRecord(node.props) ? node.props.openState : undefined;
      if (typeof open === 'string' && open !== '' && typeof node.id === 'string') stateDrawers.add(node.id);
    }
    if ((report ? REPORT_PLACES : REPORT_NODES).has(node.type)) {
      problems.push({ code: 'VIEW_COMPONENT_PLACEMENT', pointer: `${pointer}/type` });
    }
    queueFacts(node, pointer, pagers, selecting);
    if (node.type === 'kn.record-form') forms.push(`${pointer}/slots/`);
    if (node.type === 'kn.record-detail') details.push(`${pointer}/slots/`);
    problems.push(...conditionScopeProblems(node, blocks, pointer));
    // A related list is also a draft grid inside a create form (kn-dev spec p8/32 R1).
    const around = node.type === 'kn.related-list' ? [...details, ...forms] : details;
    if (RECORD_BLOCKS.has(node.type) && !around.some((block) => pointer.startsWith(block))) {
      problems.push({ code: 'VIEW_COMPONENT_PLACEMENT', pointer });
    }
    const contract = contractOf(node.type);
    if (contract === undefined) {
      problems.push({ code: 'VIEW_COMPONENT_UNKNOWN', pointer: `${pointer}/type` });
    } else if (!compatible(contract, node.componentVersion)) {
      problems.push({ code: 'VIEW_COMPONENT_VERSION', pointer: `${pointer}/componentVersion` });
    } else {
      problems.push(...contractProblems(node, contract, pointer));
      problems.push(...stateRefProblems(node, contract, isRecord(definition.state) ? definition.state : {}, pointer));
      problems.push(
        ...sourceRefProblems(node, contract, isRecord(definition.sources) ? definition.sources : {}, pointer),
      );
      problems.push(...componentRuleProblems(node, contract, initialized, pointer));
      problems.push(
        ...tableColumnProblems(node, contract.key, isRecord(definition.sources) ? definition.sources : {}, pointer),
      );
      const inForm = forms.some((form) => pointer.startsWith(form));
      problems.push(...valueInputProblems(node, contract.key, inForm, pointer));
      problems.push(
        ...moveProblems(node, contract.key, isRecord(definition.sources) ? definition.sources : {}, pointer),
      );
    }
  }
  for (const { entry, pointer } of pagers) {
    if (selecting.get(entry) !== 1) problems.push({ code: 'VIEW_PAGER_LIST', pointer });
  }
  if (stateDrawers.size > 0 && isRecord(definition.actions)) {
    for (const [name, action] of Object.entries(definition.actions)) {
      if (
        isRecord(action) &&
        (action.kind === 'openDialog' || action.kind === 'closeDialog') &&
        typeof action.nodeId === 'string' &&
        stateDrawers.has(action.nodeId)
      ) {
        problems.push({ code: 'VIEW_DRAWER_STATE_AND_ACTION', pointer: `/actions/${name}/nodeId` });
      }
    }
  }
  return problems;
}

/** What the pager rule (kn-dev spec p8/30 R2) reads of a node: a pager's entry, a list's. */
function queueFacts(
  node: Readonly<Record<string, unknown>>,
  pointer: string,
  pagers: { entry: string; pointer: string }[],
  selecting: Map<string, number>,
): void {
  const props = isRecord(node.props) ? node.props : {};
  const named = (name: string) => (typeof props[name] === 'string' && props[name] !== '' ? props[name] : null);
  if (node.type === 'kn.record-pager') {
    const entry = named('selectionState');
    if (entry !== null) pagers.push({ entry, pointer: `${pointer}/props/selectionState` });
  }
  if (node.type === 'kn.record-list') {
    const entry = named('selectState');
    if (entry !== null) selecting.set(entry, (selecting.get(entry) ?? 0) + 1);
  }
}

/**
 * Kn-dev spec p8/15 R31, R32, as Core's `table_columns` reports them: a `kn.data-table` column
 * of a `record` or `query` source that reads a relationship's label (a `reference` column, path
 * `["relationships", <f>]`, or the path `["relationships", <f>, "meta", "label"]`) needs `<f>` in
 * the source's `include` (`VIEW_SOURCE_PATH_INVALID` at `…/path/1`); a `reference` column with
 * another path is refused at `…/path`.
 */
export function tableColumnProblems(
  node: Readonly<Record<string, unknown>>,
  key: string,
  sources: Readonly<Record<string, unknown>>,
  pointer: string,
): ViewProblem[] {
  if (key !== 'kn.data-table') return [];
  const props = isRecord(node.props) ? node.props : {};
  const source =
    typeof props.source === 'string' && Object.hasOwn(sources, props.source) ? sources[props.source] : null;
  if (!isRecord(source) || (source.kind !== 'record' && source.kind !== 'query')) return [];
  const include = source.kind === 'query' && Array.isArray(source.include) ? source.include : [];
  const columns = Array.isArray(props.columns) ? props.columns : [];
  return columns.flatMap((column: unknown, index: number): ViewProblem[] => {
    if (!isRecord(column) || !Array.isArray(column.path)) return [];
    const path: readonly unknown[] = column.path;
    const at = `${pointer}/props/columns/${index}/path`;
    const relationship = path[0] === 'relationships';
    const reference = column.format === 'reference';
    if (reference && !(relationship && path.length === 2 && typeof path[1] === 'string')) {
      return [{ code: 'VIEW_SOURCE_PATH_INVALID', pointer: at }];
    }
    const label = reference || (relationship && path[2] === 'meta' && path[3] === 'label');
    return label && typeof path[1] === 'string' && !include.includes(path[1])
      ? [{ code: 'VIEW_SOURCE_PATH_INVALID', pointer: `${at}/1` }]
      : [];
  });
}

/** The props that place a bar, which `move` derives from its fields. */
const PLACED_BY_MOVE = ['start', 'end', 'duration', 'group', 'parent'];

/**
 * Kn-dev spec p8/31 R13, R14, as Core's `interval_tree` reports them: a `kn.interval-tree` with
 * `move` reads a query source between `from` and `to`, takes no prop that places a bar, and names
 * its lanes' query source only beside a lane field. The fields' types are the server's.
 */
function moveProblems(
  node: Readonly<Record<string, unknown>>,
  key: string,
  sources: Readonly<Record<string, unknown>>,
  pointer: string,
): ViewProblem[] {
  const props = isRecord(node.props) ? node.props : {};
  const { move } = props;
  if (key !== 'kn.interval-tree' || !isRecord(move)) return [];
  const bad = (name: string): ViewProblem => ({ code: 'VIEW_PROP_INVALID', pointer: `${pointer}/props/${name}` });
  const query = (name: string): boolean => {
    const source = Object.hasOwn(sources, name) ? sources[name] : undefined;
    return isRecord(source) && source.kind === 'query';
  };
  const problems = PLACED_BY_MOVE.filter((name) => Object.hasOwn(props, name)).map(bad);
  problems.push(...['from', 'to'].filter((name) => !Object.hasOwn(props, name)).map(bad));
  if (typeof props.source === 'string' && Object.hasOwn(sources, props.source) && !query(props.source)) {
    problems.push(bad('source'));
  }
  if (isRecord(move.lanes)) {
    if (!Object.hasOwn(move, 'laneField')) problems.push(bad('move/lanes'));
    if (typeof move.lanes.source === 'string' && !query(move.lanes.source)) problems.push(bad('move/lanes/source'));
  }
  return problems;
}

interface RecordBlock {
  readonly slots: string;
  readonly bound: boolean;
}

/**
 * Kn-dev spec p8/24 R3, as Core's `conditions` reports it: a `visibleWhen` reads the record of the
 * nearest `kn.record-detail` or `kn.record-form` around its node (never the node itself), and that
 * block names its collection (`VIEW_WHEN_SCOPE`). What the formula reads and types to is the
 * server's and the core's check. `blocks` holds the blocks seen so far, in node order.
 */
function conditionScopeProblems(
  node: Readonly<Record<string, unknown>>,
  blocks: RecordBlock[],
  pointer: string,
): ViewProblem[] {
  const around = blocks.findLast((block) => pointer.startsWith(block.slots));
  if (node.type === 'kn.record-detail' || node.type === 'kn.record-form') {
    const collection = isRecord(node.props) ? node.props.collection : undefined;
    blocks.push({ slots: `${pointer}/slots/`, bound: typeof collection === 'string' && collection !== '' });
  }
  return node.visibleWhen === undefined || around?.bound === true
    ? []
    : [{ code: 'VIEW_WHEN_SCOPE', pointer: `${pointer}/visibleWhen` }];
}

/**
 * The blocks that show the record of their nearest `kn.record-detail` (kn-dev spec p8/11 R2);
 * `kn.related-list` may also sit in a `kn.record-form`, as its draft lines (kn-dev spec p8/32 R1).
 * `kn.record-section` is a container, and `kn.record-control` keeps its own rule. `kn.related-record`
 * (kn-dev spec p8/29 R2) is one too; its `field` checks against the collection's facts are the server's.
 */
const RECORD_BLOCKS = new Set(['kn.record-field', 'kn.record-header', 'kn.related-list', 'kn.related-record']);

/** The value inputs of kn-dev spec p2/45 R5 and R29. */
const VALUE_INPUTS = new Set(['kn.toggle-input', 'kn.slider-input', 'kn.tag-input', 'kn.scan-input']);

/**
 * Kn-dev spec p2/45 R5, R7, R29, as Core's `value_input_rules` reports them: a value input
 * writes exactly one of `state` and `field`; a `field` sits inside a `kn.record-form`; a slider
 * over state has integer `min`, `max` and `step`. Each is `VIEW_PROP_INVALID` at the prop. The
 * field's type is the server's (`serverOnly` in the corpus) and the core's model's.
 */
export function valueInputProblems(
  node: Readonly<Record<string, unknown>>,
  key: string,
  inForm: boolean,
  pointer: string,
): ViewProblem[] {
  if (!VALUE_INPUTS.has(key)) return [];
  const props = isRecord(node.props) ? node.props : {};
  const named = (name: string) => typeof props[name] === 'string' && props[name] !== '';
  const at = (name: string) => ({ code: 'VIEW_PROP_INVALID', pointer: `${pointer}/props/${name}` });
  if (named('state') && named('field')) return [at('field')];
  if (!named('state') && !named('field')) return [at('state')];
  if (named('field')) return inForm ? [] : [at('field')];
  if (key !== 'kn.slider-input') return [];
  return ['min', 'max', 'step'].filter((name) => name in props && !Number.isInteger(props[name])).map(at);
}

/** The props of a `date-range` initializer that name the entries it writes (kn-dev spec p2/43 R31). */
const DATE_RANGE_ENTRIES = ['fromState', 'toState', 'previousFromState', 'previousToState', 'presetState'] as const;

/**
 * What a props schema cannot say (kn-dev spec p2/43), as Core's `component_rules` reports it: a
 * `date-range` initializer's entries are written by no earlier initializer of the view
 * (`VIEW_STATE_ASSIGNMENT`, R31) and its `defaultPreset` is one of its `presets` (R29);
 * `kn.chart`'s `seriesBy` splits exactly one measure (`VIEW_PROP_INVALID`, R13), a scatter has
 * exactly two and no `points` (kn-dev spec p11/04 R28), and only its bars
 * are `horizontal` (kn-dev spec p8/36 R39); `kn.text`'s `content` is a rich text document (kn-dev
 * spec p11/04 R33). `initialized` holds the entries claimed so far, in node order.
 */
export function componentRuleProblems(
  node: Readonly<Record<string, unknown>>,
  contract: ViewComponentContract,
  initialized: Set<string>,
  pointer: string,
): ViewProblem[] {
  const props = isRecord(node.props) ? node.props : {};
  const problems: ViewProblem[] = [];
  if (contract.stateInit === 'date-range') {
    for (const name of DATE_RANGE_ENTRIES) {
      const entry = props[name];
      if (typeof entry !== 'string' || entry === '') {
        continue;
      }
      if (initialized.has(entry)) {
        problems.push({ code: 'VIEW_STATE_ASSIGNMENT', pointer: `${pointer}/props/${name}` });
      }
      initialized.add(entry);
    }
    if (
      Array.isArray(props.presets) &&
      typeof props.defaultPreset === 'string' &&
      !props.presets.includes(props.defaultPreset)
    ) {
      problems.push({ code: 'VIEW_PROP_INVALID', pointer: `${pointer}/props/defaultPreset` });
    }
  }
  problems.push(...controlRuleProblems(node, contract, pointer));
  if (contract.key === 'kn.text' && Object.hasOwn(props, 'content') && !isRichTextDocument(props.content)) {
    problems.push({ code: 'VIEW_PROP_INVALID', pointer: `${pointer}/props/content` });
  }
  const scatter = props.kind === 'scatter';
  if (contract.key === 'kn.chart' && scatter) {
    if (Array.isArray(props.measures) && props.measures.length !== 2) {
      problems.push({ code: 'VIEW_PROP_INVALID', pointer: `${pointer}/props/measures` });
    }
    if (Object.hasOwn(props, 'points')) {
      problems.push({ code: 'VIEW_PROP_INVALID', pointer: `${pointer}/props/points` });
    }
  }
  if (
    contract.key === 'kn.chart' &&
    !scatter &&
    Object.hasOwn(props, 'seriesBy') &&
    Array.isArray(props.measures) &&
    props.measures.length > 1
  ) {
    problems.push({ code: 'VIEW_PROP_INVALID', pointer: `${pointer}/props/seriesBy` });
  }
  if (
    contract.key === 'kn.chart' &&
    props.orientation === 'horizontal' &&
    typeof props.kind === 'string' &&
    props.kind !== 'bar'
  ) {
    problems.push({ code: 'VIEW_PROP_INVALID', pointer: `${pointer}/props/orientation` });
  }
  problems.push(...mediaRuleProblems(contract.key, props, pointer));
  return problems;
}

/**
 * Kn-dev spec p2/45 R20, R23, as Core's `media_rules` reports them (all `VIEW_PROP_INVALID`):
 * `kn.image` names exactly one of `url` and `attachment`, and an `alt` unless it is
 * `decorative`; `kn.map` names exactly one of `source` and `field`, and a source map names its
 * `rows`, `location` and `label`.
 */
function mediaRuleProblems(key: string, props: Readonly<Record<string, unknown>>, pointer: string): ViewProblem[] {
  const pair =
    key === 'kn.image' ? (['url', 'attachment'] as const) : key === 'kn.map' ? (['source', 'field'] as const) : null;
  if (pair === null) return [];
  const named = (name: string) => props[name] !== undefined && props[name] !== null && props[name] !== '';
  const at = (name: string): ViewProblem => ({ code: 'VIEW_PROP_INVALID', pointer: `${pointer}/props/${name}` });
  const problems: ViewProblem[] = [];
  const [one, other] = pair;
  if (named(one) && named(other)) problems.push(at(other));
  if (!named(one) && !named(other)) problems.push(at(one));
  if (key === 'kn.image' && props.decorative !== true && !named('alt')) problems.push(at('alt'));
  if (key === 'kn.map' && named('source')) {
    for (const name of ['rows', 'location', 'label']) {
      if (!named(name)) problems.push(at(name));
    }
  }
  return problems;
}

/**
 * What the layout and display controls' props schemas cannot say (kn-dev spec p2/44), as Core's
 * `control_rules` reports it: a `kn.tab` or `kn.accordion-item` key is unique among its siblings
 * (R10, R15); a `kn.alert` has a title or a description (R21); a `kn.timeline` reads its record's
 * activity or a source, exactly one, and a source timeline names its `rows` (R32); a
 * `kn.progress`'s thresholds ascend (R37).
 */
export function controlRuleProblems(
  node: Readonly<Record<string, unknown>>,
  contract: ViewComponentContract,
  pointer: string,
): ViewProblem[] {
  const props = isRecord(node.props) ? node.props : {};
  const problems: ViewProblem[] = [];
  const at = `${pointer}/props`;
  if (contract.key === 'kn.tabs' || contract.key === 'kn.accordion') {
    const slot = contract.key === 'kn.tabs' ? 'tabs' : 'items';
    const children = isRecord(node.slots) && Array.isArray(node.slots[slot]) ? node.slots[slot] : [];
    const seen = new Set<string>();
    children.forEach((child: unknown, index: number) => {
      const key = isRecord(child) && isRecord(child.props) ? child.props.key : undefined;
      if (typeof key !== 'string') {
        return;
      }
      if (seen.has(key)) {
        problems.push({ code: 'VIEW_PROP_INVALID', pointer: `${pointer}/slots/${slot}/${index}/props/key` });
      }
      seen.add(key);
    });
  }
  if (contract.key === 'kn.alert' && !Object.hasOwn(props, 'title') && !Object.hasOwn(props, 'description')) {
    problems.push({ code: 'VIEW_PROP_INVALID', pointer: at });
  }
  if (contract.key === 'kn.timeline') {
    const activity = props.activity === true;
    const source = Object.hasOwn(props, 'source');
    if (activity === source) {
      problems.push({ code: 'VIEW_PROP_INVALID', pointer: at });
    } else if (source && !Object.hasOwn(props, 'rows')) {
      problems.push({ code: 'VIEW_PROP_REQUIRED', pointer: `${at}/rows` });
    }
  }
  if (contract.key === 'kn.progress' && Array.isArray(props.thresholds)) {
    const froms = props.thresholds.flatMap((threshold: unknown) =>
      isRecord(threshold) && typeof threshold.from === 'number' ? [threshold.from] : [],
    );
    if (froms.some((from, index) => index > 0 && (froms[index - 1] as number) >= from)) {
      problems.push({ code: 'VIEW_PROP_INVALID', pointer: `${at}/thresholds` });
    }
  }
  return problems;
}

/** What [`portabilityProblems`] checks a definition for: the view's area and the required renderers. */
export interface Portability {
  readonly area: 'app' | 'portal' | 'setup';
  /** `ui.portability.required-renderers` (client visibility; R7). */
  readonly requiredRenderers: readonly string[];
}

/**
 * Kn-dev spec ops/ui-portability R6, R8, R9, R12: Core's write checks of a view's nodes, mirrored.
 * A view of area `setup` is exempt. An authoring node is `VIEW_SETUP_CODE` and nothing else; a
 * runtime node without a required renderer is `VIEW_RENDERER_MISSING`, both at the node.
 */
export function portabilityProblems(
  definition: unknown,
  contractOf: (key: string) => (ViewComponentContract & { readonly bundle?: string | null }) | undefined,
  { area, requiredRenderers }: Portability,
): ViewProblem[] {
  if (area === 'setup' || !isRecord(definition)) {
    return [];
  }
  const problems: ViewProblem[] = [];
  for (const { node, pointer } of walkNodes(definition.nodes)) {
    if (!isRecord(node) || node.kind !== 'component' || typeof node.type !== 'string') {
      continue;
    }
    const contract = contractOf(node.type);
    if (contract === undefined) {
      continue;
    }
    const renderers = contract.renderers ?? ['web'];
    if (isAuthoring(contract)) {
      problems.push({ code: 'VIEW_SETUP_CODE', pointer });
    } else if (requiredRenderers.some((renderer) => !renderers.includes(renderer))) {
      problems.push({ code: 'VIEW_RENDERER_MISSING', pointer });
    }
  }
  return problems;
}

function bindingDepthProblems(value: unknown, pointer: string, limit: number, depth = 0): ViewProblem[] {
  if (depth > MAX_WALK_DEPTH) {
    return [{ code: 'VIEW_LIMIT_EXCEEDED', pointer }];
  }
  if (Array.isArray(value)) {
    return value.flatMap((item, index) => bindingDepthProblems(item, `${pointer}/${index}`, limit, depth + 1));
  }
  if (!isRecord(value)) {
    return [];
  }
  if (Array.isArray(value.path) && typeof value.$source === 'string' && value.path.length > limit) {
    return [{ code: 'VIEW_LIMIT_EXCEEDED', pointer: `${pointer}/path` }];
  }
  return Object.entries(value).flatMap(([name, item]) =>
    bindingDepthProblems(item, `${pointer}/${name}`, limit, depth + 1),
  );
}

/** UTF-8 bytes of a definition's JSON. */
export function definitionBytes(definition: unknown): number {
  return new TextEncoder().encode(JSON.stringify(definition) ?? '').length;
}

/**
 * The effective limits, enforced again on what the runtime receives (spec p2/29 R17): over-limit
 * data is refused, never truncated. `limits` are the render document's.
 */
export function limitProblems(definition: unknown, limits: ViewRenderDocumentEffectiveLimits): ViewProblem[] {
  if (!isRecord(definition)) {
    return [];
  }
  const over = (pointer: string): ViewProblem => ({ code: 'VIEW_LIMIT_EXCEEDED', pointer });
  const problems: ViewProblem[] = [];
  if (definitionBytes(definition) > limits.maxBytes) {
    problems.push(over(''));
  }
  let count = 0;
  let deepest = 0;
  for (const { node, pointer, depth } of walkNodes(definition.nodes)) {
    count += 1;
    deepest = Math.max(deepest, depth);
    if (depth > limits.maxDepth) {
      problems.push(over(pointer));
      break;
    }
    if (isRecord(node) && isRecord(node.events)) {
      for (const [event, list] of Object.entries(node.events)) {
        if (Array.isArray(list) && list.length > limits.maxActionsPerEvent) {
          problems.push(over(`${pointer}/events/${event}`));
        }
      }
    }
  }
  if (count > limits.maxNodes) {
    problems.push(over('/nodes'));
  }
  const sources = isRecord(definition.sources) ? definition.sources : {};
  if (Object.keys(sources).length > limits.maxSources) {
    problems.push(over('/sources'));
  }
  for (const [name, source] of Object.entries(sources)) {
    if (isRecord(source) && typeof source.pageSize === 'number' && source.pageSize > limits.maxSourcePageSize) {
      problems.push(over(`/sources/${name}/pageSize`));
    }
  }
  const actions = isRecord(definition.actions) ? definition.actions : {};
  if (Object.keys(actions).length > limits.maxActions) {
    problems.push(over('/actions'));
  }
  problems.push(...bindingDepthProblems(definition, '', limits.maxBindingSegments));
  return problems;
}
