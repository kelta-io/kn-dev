// Record pages and record forms in the builder (kn-dev spec p2/35 R16, p2/34 R3, R11). A record page
// is a view whose root data block is `kn.record-detail`, a record form one whose root data block is
// `kn.record-form`; either has its collection as a literal and the id bound to the route. The
// builder recognises one from its definition alone, so a page opened later, by any path, gets the
// same help: the collection's fields in the palette, field labels on the canvas, a record to
// preview and the offer to assign it to its slot. These names are the protocol's (spec p2/34 R3,
// R11, R15), not choices a view makes.
import {
  type ApiClient,
  type CollectionSchema,
  etagOf,
  fetchAllByKey,
  type QueryPair,
  records,
  type ViewDefinition,
} from '@kn/sdk';
import { PROFILES, SLOT_ASSIGNMENTS, VIEWS } from '../../api.ts';
import { type BuilderNode, type ComponentNode, locate, walk } from './model.ts';

export const RECORD_DETAIL = 'kn.record-detail';
export const RECORD_FORM = 'kn.record-form';
export const RECORD_FIELD = 'kn.record-field';
export const RECORD_CONTROL = 'kn.record-control';
export const RECORD_SECTION = 'kn.record-section';

/** The page slots a record view is assigned to. */
export type PageSlot = 'detail.page' | 'form.page';
export const DETAIL_PAGE: PageSlot = 'detail.page';
export const FORM_PAGE: PageSlot = 'form.page';

/** Which routes and chrome a view or an assignment is for. */
export type Area = 'app' | 'setup';

/** What a page slot's view is made of. */
export interface PageKind {
  readonly slot: PageSlot;
  /** The root data block. */
  readonly block: string;
  /** The block that places one field. */
  readonly field: string;
  /** The root block's slot that holds the sections. */
  readonly body: string;
  /** The middle segment of the tenant's view and assignment names. */
  readonly prefix: string;
}

export const PAGE_KINDS: Readonly<Record<PageSlot, PageKind>> = {
  'detail.page': { slot: DETAIL_PAGE, block: RECORD_DETAIL, field: RECORD_FIELD, body: 'body', prefix: 'record-page' },
  'form.page': { slot: FORM_PAGE, block: RECORD_FORM, field: RECORD_CONTROL, body: 'sections', prefix: 'record-form' },
};

/** A slot prop's value, else the detail page. */
export const pageSlotOf = (value: unknown): PageSlot => (value === FORM_PAGE ? FORM_PAGE : DETAIL_PAGE);

const isComponent = (node: unknown): node is ComponentNode =>
  typeof node === 'object' && node !== null && (node as { kind?: unknown }).kind === 'component';

const routedId = (value: unknown): boolean =>
  typeof value === 'object' && value !== null && (value as Readonly<Record<string, unknown>>).$route === 'id';

/** The record block around `id` (or `id` itself) with a literal collection: whose fields it names. */
export function recordAround(
  definition: ViewDefinition,
  id: string,
): { readonly collection: string; readonly block: string; readonly own: boolean } | null {
  for (let at = locate(definition, id); at !== undefined; at = locate(definition, at.parent ?? '')) {
    const { node } = at;
    if (isComponent(node) && (node.type === RECORD_DETAIL || node.type === RECORD_FORM)) {
      const { collection } = node.props;
      return typeof collection === 'string' && collection !== ''
        ? { collection, block: node.type, own: node.id === id }
        : null;
    }
  }
  return null;
}

/** A record view: its collection and kind. */
export interface RecordPage {
  readonly collection: string;
  readonly kind: PageKind;
}

/**
 * The record view `definition` is, or null. As the server reads it (kn-core
 * `core_views::is_record_page`): the first record block, depth first, with a literal `collection`
 * and `id` bound to `{"$route": "id"}`.
 */
export function recordPageOf(definition: ViewDefinition): RecordPage | null {
  for (const { node } of walk(definition)) {
    const kind = isComponent(node) ? Object.values(PAGE_KINDS).find((item) => item.block === node.type) : undefined;
    if (kind !== undefined && isComponent(node)) {
      const { collection, id } = node.props;
      return typeof collection === 'string' && collection !== '' && routedId(id) ? { collection, kind } : null;
    }
  }
  return null;
}

/** The collection `definition` is the `slot` view of, or null. */
export function recordPageCollection(definition: ViewDefinition, slot: PageSlot = DETAIL_PAGE): string | null {
  const page = recordPageOf(definition);
  return page?.kind.slot === slot ? page.collection : null;
}

/** The field names placed as `kind`'s field block anywhere in `definition`. */
export function placedFields(
  definition: ViewDefinition,
  kind: PageKind = PAGE_KINDS[DETAIL_PAGE],
): ReadonlySet<string> {
  const placed = new Set<string>();
  for (const { node } of walk(definition)) {
    if (isComponent(node) && node.type === kind.field && typeof node.props.field === 'string') {
      placed.add(node.props.field);
    }
  }
  return placed;
}

/** A field's label as the schema has it: its display name, else its name. */
export function fieldLabel(schema: CollectionSchema | null, name: string): string {
  const field = schema?.fields.find((item) => item.name === name);
  return field?.displayName ?? name;
}

type SchemaField = CollectionSchema['fields'][number];

/** Whether a form can hold a control for the field: the server writes it otherwise. */
export const formable = (field: SchemaField): boolean =>
  !field.systemMaintained && field.computed !== true && field.readOnly !== true;

/** Whether a form must hold the field to save (kn-core `VIEW_FORM_REQUIRED_FIELD_MISSING`). */
const mustSupply = (field: SchemaField): boolean => formable(field) && field.required && field.default === undefined;

/** `text` as one segment of a config-item name: every character the grammar refuses as `-`. */
function nameSegment(text: string, fallback: string): string {
  const segment = text
    .toLowerCase()
    .replace(/[^a-z0-9-]/g, '-')
    .replace(/^[^a-z]+/, '');
  return segment === '' ? fallback : segment;
}

const NAME_MAX = 100;

/** `tenant.<prefix>.<collection><suffix>`, the collection cut so that the whole fits. */
function tenantName(prefix: string, collection: string, suffix: string): string {
  const stem = `tenant.${prefix}.${nameSegment(collection, 'collection')}`
    .slice(0, NAME_MAX - suffix.length)
    .replace(/-+$/, '');
  return `${stem}${suffix}`;
}

/**
 * A name in the config-item grammar (`^[a-z][a-z0-9-]*(\.[a-z][a-z0-9-]*)+$`, at most 100) for a
 * tenant's row about `collection`: `tenant.record-page.<collection>` for a page,
 * `tenant.record-form.<collection>` for a form, every character the grammar refuses as `-`. A long
 * name is cut before `suffix`, which is kept whole.
 */
export function recordPageName(collection: string, slot: PageSlot = DETAIL_PAGE, suffix = ''): string {
  return tenantName(PAGE_KINDS[slot].prefix, collection, suffix);
}

/** The component versions a derived form names, from the catalog the caller has. */
export type VersionOf = (key: string) => string | undefined;

const CONTROL_PROPS = ['field', 'label', 'help', 'span', 'readOnly', 'required'] as const;

function component(
  id: string,
  type: string,
  version: string,
  props: Readonly<Record<string, unknown>>,
  slots: ComponentNode['slots'] = {},
): ComponentNode {
  return { kind: 'component', id, type, componentVersion: version, props: { ...props }, slots, events: {} };
}

/**
 * "Start from the detail page" (spec p2/34 Q1, p2/35 R16): a form view of `schema`'s collection
 * from a detail view. Each record section keeps its title, columns and collapse, and each of its
 * record fields a form can hold becomes a record control with the same label, help, span and
 * flags. Blocks a form has no place for (the header, related lists, other blocks) are left out.
 * Every field the form must supply and the page left out is added, so the form can publish.
 */
export function formFromDetail(detail: ViewDefinition, schema: CollectionSchema, versionOf: VersionOf): ViewDefinition {
  const versions = {
    form: versionOf(RECORD_FORM),
    control: versionOf(RECORD_CONTROL),
    section: versionOf(RECORD_SECTION),
  };
  if (versions.form === undefined || versions.control === undefined || versions.section === undefined) {
    throw new Error('the catalog has no record form blocks');
  }
  const fields = new Map(schema.fields.map((field) => [field.name, field]));
  const taken = new Set<string>(['form']);
  const unique = (id: string): string => {
    let next = id;
    for (let n = 2; taken.has(next); n += 1) {
      next = `${id}${n}`;
    }
    taken.add(next);
    return next;
  };
  const placed = new Set<string>();
  const control = (node: ComponentNode): ComponentNode | null => {
    const name = node.props.field;
    const field = typeof name === 'string' ? fields.get(name) : undefined;
    if (field === undefined || !formable(field) || placed.has(field.name)) {
      return null;
    }
    placed.add(field.name);
    const props = Object.fromEntries(
      CONTROL_PROPS.flatMap((key) => (key in node.props ? [[key, node.props[key]]] : [])),
    );
    return component(unique(node.id), RECORD_CONTROL, versions.control ?? '', props);
  };
  const sections: ComponentNode[] = [];
  const root = [...walk(detail)]
    .map((entry) => entry.node)
    .find((node) => isComponent(node) && node.type === RECORD_DETAIL);
  for (const { node } of root === undefined ? [] : walk({ ...detail, nodes: [root] })) {
    if (!isComponent(node) || node.type !== RECORD_SECTION) {
      continue;
    }
    const children = (node.slots.children ?? [])
      .filter((child: BuilderNode): child is ComponentNode => isComponent(child) && child.type === RECORD_FIELD)
      .map(control)
      .filter((child): child is ComponentNode => child !== null);
    if (children.length > 0) {
      const props = Object.fromEntries(
        (['title', 'columns', 'collapsed'] as const).flatMap((key) =>
          key in node.props ? [[key, node.props[key]]] : [],
        ),
      );
      sections.push(component(unique(node.id), RECORD_SECTION, versions.section, props, { children }));
    }
  }
  const missing = schema.fields.filter((field) => mustSupply(field) && !placed.has(field.name));
  const extra = missing.map((field) =>
    component(unique(`control-${field.name}`), RECORD_CONTROL, versions.control ?? '', { field: field.name }),
  );
  const [first, ...rest] = sections;
  const body =
    first === undefined
      ? extra.length === 0
        ? []
        : [component(unique('fields'), RECORD_SECTION, versions.section, {}, { children: extra })]
      : [{ ...first, slots: { children: [...(first.slots.children ?? []), ...extra] } }, ...rest];
  return {
    schemaVersion: 1,
    state: {},
    sources: {},
    actions: {},
    nodes: [
      component(
        'form',
        RECORD_FORM,
        versions.form,
        { collection: schema.name, id: { $route: 'id' } },
        { sections: body },
      ),
    ],
  };
}

/** Who an assignment is for: a profile's name, or null for everyone (spec p2/34 R17). */
export type Audience = string | null;

/** A slot assignment row as the setup screens read it. */
export interface Assignment {
  readonly id: string;
  readonly name: string;
  readonly slot: string;
  readonly area: Area;
  readonly profile: Audience;
  readonly active: boolean;
  readonly title: string | null;
  readonly sortOrder: number;
  readonly target: { readonly kind?: string; readonly ref?: string; readonly params?: unknown } | null;
  /** The row's `If-Match`; null when it was read without `updatedAt`. */
  readonly etag: string | null;
}

/** The key the server keeps one active page row for (`slotDuplicate`; spec p8/38 R12). */
export interface AssignmentKey {
  readonly collection: string;
  readonly area: Area;
  readonly slot: string;
  readonly profile: Audience;
}

const textOf = (value: unknown): string | null => (typeof value === 'string' && value !== '' ? value : null);

function assignmentOf(row: { readonly id: string; readonly attributes: object }): Assignment {
  const a = row.attributes as Readonly<Record<string, unknown>>;
  const updatedAt = textOf(a.updatedAt);
  return {
    id: row.id,
    name: String(a.name),
    slot: String(a.slot),
    area: a.area === 'setup' ? 'setup' : 'app',
    profile: textOf(a.profile),
    active: a.active !== false,
    title: textOf(a.title),
    sortOrder: typeof a.sortOrder === 'number' ? a.sortOrder : 0,
    target:
      typeof a.target === 'object' && a.target !== null && !Array.isArray(a.target)
        ? (a.target as Assignment['target'])
        : null,
    etag: updatedAt === null ? null : etagOf(updatedAt),
  };
}

/** Every assignment of `collection`, by name; `only` narrows them to one slot of one area. */
export async function assignmentsOf(
  api: ApiClient,
  collection: string,
  only?: { readonly area: Area; readonly slot: string },
  options: { readonly signal?: AbortSignal } = {},
): Promise<readonly Assignment[]> {
  const filters: QueryPair[] = [['filter[collection][eq]', collection]];
  if (only !== undefined) {
    filters.push(['filter[slot][eq]', only.slot], ['filter[area][eq]', only.area]);
  }
  return (await fetchAllByKey(api, `/api/${SLOT_ASSIGNMENTS}`, 'name', filters, options)).map(assignmentOf);
}

/** `rows`' one for `profile`: the active one, else the first inactive by name (spec p8/38 R12). */
export function assignmentFor(rows: readonly Assignment[], profile: Audience): Assignment | null {
  const own = rows.filter((row) => row.profile === profile);
  return own.find((row) => row.active) ?? [...own].sort((a, b) => (a.name < b.name ? -1 : 1))[0] ?? null;
}

/** The view a row shows, or null: a component, or no readable target. */
export const viewOf = (row: Assignment | null): string | null =>
  row?.target?.kind === 'view' && typeof row.target.ref === 'string' ? row.target.ref : null;

/**
 * The `slot` assignment of `collection` in `area` for `profile`, else (null) the one that applies to
 * every profile (spec p2/34 R17: a row with no profile). The server keeps one such active row per
 * key (`slotDuplicate`), so another area's or profile's row never answers (spec p8/38 R12). An
 * inactive row counts too: assigning reuses it.
 */
export async function defaultAssignment(
  api: ApiClient,
  collection: string,
  area: Area,
  slot: PageSlot = DETAIL_PAGE,
  profile: Audience = null,
): Promise<Assignment | null> {
  return assignmentFor(await assignmentsOf(api, collection, { area, slot }), profile);
}

/** How many names a new assignment tries before it gives up. */
const NAME_TRIES = 99;
/** A profile's part of a name is cut to this, so the collection stays readable. */
const PROFILE_NAME_MAX = 40;

/**
 * The `n`th name of a new assignment row (spec p8/38 R14): `recordPageName` for a page slot,
 * `tenant.<slot, dots as dashes>.<collection>` for another, with `.setup` for a setup row, then
 * `.<profile>` for a profile's, then `-n` from the second on.
 */
export function assignmentName(key: AssignmentKey, n = 1): string {
  const prefix = Object.values(PAGE_KINDS).find((kind) => kind.slot === key.slot)?.prefix;
  const profile =
    key.profile === null ? '' : `.${nameSegment(key.profile, 'profile').slice(0, PROFILE_NAME_MAX).replace(/-+$/, '')}`;
  const suffix = `${key.area === 'setup' ? '.setup' : ''}${profile}${n === 1 ? '' : `-${n}`}`;
  return tenantName(prefix ?? nameSegment(key.slot, 'slot'), key.collection, suffix);
}

/**
 * A free name for a new assignment row (spec p8/38 R14). `name` is unique per tenant and any row may
 * hold it, the other area's included, so a taken one gets `-2`, `-3` and so on.
 */
export async function freeAssignmentName(api: ApiClient, key: AssignmentKey): Promise<string> {
  for (let n = 1; n <= NAME_TRIES; n += 1) {
    const name = assignmentName(key, n);
    const found = await records(api, SLOT_ASSIGNMENTS).list({ filter: { name: { eq: name } } });
    if (found.data.length === 0) {
      return name;
    }
  }
  throw new Error(`no free ${key.slot} assignment name for ${key.collection}`);
}

/** The write options of a row last read as `row`. */
export const matching = (row: Assignment): { readonly ifMatch?: string } =>
  row.etag === null ? {} : { ifMatch: row.etag };

/**
 * Assigns `view` to `collection`'s `slot` in `area`, the view's own, for `profile` (null: everyone):
 * a new `tenant.` row, or the existing row of that key pointed at it and turned on. The view must
 * already be published (spec p2/34 R16).
 */
export async function assignRecordPage(
  api: ApiClient,
  collection: string,
  view: string,
  area: Area,
  slot: PageSlot = DETAIL_PAGE,
  profile: Audience = null,
): Promise<void> {
  const rows = records(api, SLOT_ASSIGNMENTS);
  const target = { kind: 'view', ref: view };
  const existing = await defaultAssignment(api, collection, area, slot, profile);
  if (existing === null) {
    const name = await freeAssignmentName(api, { collection, area, slot, profile });
    await rows.create({
      attributes: { name, slot, area, collection, ...(profile === null ? {} : { profile }), target, active: true },
    });
    return;
  }
  await rows.update(existing.id, { attributes: { target, active: true } }, matching(existing));
}

/** The names of the profiles a page can be for; a module's or an app's own profiles hold no person. */
export async function profileNames(
  api: ApiClient,
  options: { readonly signal?: AbortSignal } = {},
): Promise<readonly string[]> {
  const rows = await fetchAllByKey(api, `/api/${PROFILES}`, 'name', [], options);
  return rows.flatMap((row) => {
    const a = row.attributes as Readonly<Record<string, unknown>>;
    return typeof a.name === 'string' && a.servicePrincipal !== true && a.delegation !== true ? [a.name] : [];
  });
}

/** The display name of each of `names`, by view name; one that cannot be read is left out. */
export async function viewDisplayNames(
  api: ApiClient,
  names: readonly string[],
): Promise<Readonly<Record<string, string>>> {
  const wanted = [...new Set(names)];
  const found: Record<string, string> = {};
  for (let start = 0; start < wanted.length; start += 50) {
    const rows = await fetchAllByKey(api, `/api/${VIEWS}`, 'name', [
      ['filter[name][in]', wanted.slice(start, start + 50).join(',')],
      [`fields[${VIEWS}]`, 'name,displayName'],
    ]);
    for (const row of rows) {
      const { name, displayName } = row.attributes as { readonly name?: unknown; readonly displayName?: unknown };
      if (typeof name === 'string' && typeof displayName === 'string' && displayName !== '') {
        found[name] = displayName;
      }
    }
  }
  return found;
}

/**
 * The view assigned to `collection`'s `slot` in `area` for every profile, by name, else null. A row
 * turned off shows nothing, so its view is not the assigned one (spec p8/38 R13).
 */
export async function assignedView(
  api: ApiClient,
  collection: string,
  area: Area,
  slot: PageSlot,
): Promise<string | null> {
  const assigned = await defaultAssignment(api, collection, area, slot);
  return assigned?.active === true ? viewOf(assigned) : null;
}

/**
 * The detail page a form starts from (spec p2/34 Q1): the view assigned to the collection's
 * `detail.page` in `area` for every profile, else the generated page (the core's default page of the
 * definition, kn-dev spec ops/ui-ledger R23).
 */
export async function detailPageOf(
  api: ApiClient,
  schema: CollectionSchema,
  area: Area,
  generated: (schema: CollectionSchema) => ViewDefinition,
): Promise<ViewDefinition> {
  const name = await assignedView(api, schema.name, area, DETAIL_PAGE);
  if (name !== null) {
    const found = await records(api, VIEWS).list({ filter: { name: { eq: name } } });
    const definition = found.data[0]?.attributes.definition as unknown as ViewDefinition | undefined;
    if (definition !== undefined && recordPageCollection(definition, DETAIL_PAGE) === schema.name) {
      return definition;
    }
  }
  return generated(schema);
}
