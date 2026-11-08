// A record page in the builder (kn-dev spec p2/35 R16, p2/34): a view whose root data block is
// `kn.record-detail` with its collection as a literal and the id bound to the route. The builder
// recognises one from its definition alone, so a record page opened later, by any path, gets the
// same help: the collection's fields in the palette, field labels on the canvas, a record to
// preview and the offer to assign it. These names are the protocol's (spec p2/34 R3, R15), not
// choices a view makes.
import { type ApiClient, type CollectionSchema, records, type ViewDefinition } from '@kn/sdk';
import { SLOT_ASSIGNMENTS } from '../../api.ts';
import { type ComponentNode, walk } from './model.ts';

export const RECORD_DETAIL = 'kn.record-detail';
export const RECORD_FIELD = 'kn.record-field';
export const RECORD_SECTION = 'kn.record-section';
/** The slot a record page is assigned to. */
export const DETAIL_PAGE = 'detail.page';

const isComponent = (node: unknown): node is ComponentNode =>
  typeof node === 'object' && node !== null && (node as { kind?: unknown }).kind === 'component';

/**
 * The collection `definition` is the record page of, or null. As the server reads it (kn-core
 * `core_views::is_record_page`): the first `kn.record-detail`, depth first, with a literal
 * `collection` and `id` bound to `{"$route": "id"}`.
 */
export function recordPageCollection(definition: ViewDefinition): string | null {
  for (const { node } of walk(definition)) {
    if (isComponent(node) && node.type === RECORD_DETAIL) {
      const { collection, id } = node.props;
      const routed = typeof id === 'object' && id !== null && (id as Readonly<Record<string, unknown>>).$route === 'id';
      return typeof collection === 'string' && collection !== '' && routed ? collection : null;
    }
  }
  return null;
}

/** The field names placed as `kn.record-field` anywhere in `definition`. */
export function placedFields(definition: ViewDefinition): ReadonlySet<string> {
  const placed = new Set<string>();
  for (const { node } of walk(definition)) {
    if (isComponent(node) && node.type === RECORD_FIELD && typeof node.props.field === 'string') {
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

/**
 * A name in the config-item grammar (`^[a-z][a-z0-9-]*(\.[a-z][a-z0-9-]*)+$`, at most 100) for a
 * tenant's row about `collection`: `tenant.record-page.<collection>`, with every character the
 * grammar refuses as `-`.
 */
export function recordPageName(collection: string): string {
  const segment = collection
    .toLowerCase()
    .replace(/[^a-z0-9-]/g, '-')
    .replace(/^[^a-z]+/, '');
  return `tenant.record-page.${segment === '' ? 'collection' : segment}`.slice(0, 100).replace(/-+$/, '');
}

/** A slot assignment row as the builder reads it. */
export interface Assignment {
  readonly id: string;
  readonly name: string;
  readonly profile: string | null;
  readonly active: boolean;
  readonly target: { readonly kind?: string; readonly ref?: string } | null;
}

/**
 * The `detail.page` assignment of `collection` that applies to every profile, if any (spec p2/34
 * R17: a row with no profile). An inactive row counts too: assigning reuses it.
 */
export async function defaultAssignment(api: ApiClient, collection: string): Promise<Assignment | null> {
  const found = await records(api, SLOT_ASSIGNMENTS).list({
    filter: { slot: { eq: DETAIL_PAGE }, collection: { eq: collection } },
  });
  const rows = found.data.map((row) => {
    const a = row.attributes;
    const target = a.target;
    return {
      id: row.id,
      name: a.name,
      profile: a.profile === '' ? null : a.profile,
      active: a.active !== false,
      target:
        typeof target === 'object' && target !== null && !Array.isArray(target)
          ? (target as Assignment['target'])
          : null,
    };
  });
  const general = rows.filter((row) => row.profile === null);
  return general.find((row) => row.active) ?? general[0] ?? null;
}

/**
 * Assigns `view` as `collection`'s record page for every profile: a new `tenant.` row, or the
 * existing row pointed at it. The view must already be published (spec p2/34 R16).
 */
export async function assignRecordPage(
  api: ApiClient,
  collection: string,
  view: string,
  area: 'app' | 'setup',
): Promise<void> {
  const rows = records(api, SLOT_ASSIGNMENTS);
  const target = { kind: 'view', ref: view };
  const existing = await defaultAssignment(api, collection);
  if (existing === null) {
    await rows.create({
      attributes: { name: recordPageName(collection), slot: DETAIL_PAGE, area, collection, target, active: true },
    });
    return;
  }
  await rows.update(existing.id, { attributes: { target, active: true } });
}
