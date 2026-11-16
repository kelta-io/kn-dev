// The profile editor's rules (kn-dev spec p2/04 → The shell): the catalog grouped for the System
// permissions tab, the grant rows read as drafts, and each tab's Save as the list of record writes
// that turns the rows into the draft (one at a time; the first error stops it). A reference is a
// relationship (spec p2/40 D6); it is read from `relationships`, or from `attributes` before p2/40.
import type { JsonApiResource } from '@kn/sdk';

export { PROFILES } from '../../api.ts';

import { COLLECTIONS, PROFILES } from '../../api.ts';
export const SYSTEM_GRANTS = 'profile-system-permissions';
export const OBJECT_GRANTS = 'profile-object-permissions';
export const FIELD_GRANTS = 'profile-field-permissions';

/** The record actions of an object grant, in the order the editor shows them. */
export const ACTIONS = ['canRead', 'canCreate', 'canEdit', 'canDelete'] as const;
export type Action = (typeof ACTIONS)[number];
export type Flags = Readonly<Record<Action, boolean>>;
export const NO_FLAGS: Flags = { canRead: false, canCreate: false, canEdit: false, canDelete: false };

/** The catalog's record actions (`dataActions`), by the grant flag they stand for. */
const DATA_ACTION: Readonly<Record<Action, string>> = {
  canRead: 'read',
  canCreate: 'create',
  canEdit: 'edit',
  canDelete: 'delete',
};

export const VISIBILITIES = ['VISIBLE', 'READ_ONLY', 'HIDDEN'] as const;
export type Visibility = (typeof VISIBILITIES)[number];

const isObject = (value: unknown): value is Readonly<Record<string, unknown>> =>
  typeof value === 'object' && value !== null && !Array.isArray(value);

const str = (value: unknown): string => (typeof value === 'string' ? value : '');

/** The id a reference field names: its relationship's, else its attribute (before p2/40). */
export function refOf(resource: JsonApiResource, field: string): string {
  const relationships: unknown = (resource as { readonly relationships?: unknown }).relationships;
  if (isObject(relationships)) {
    const relationship = relationships[field];
    if (isObject(relationship) && isObject(relationship.data)) {
      return str(relationship.data.id);
    }
  }
  return str(resource.attributes[field]);
}

/** A write body: `attributes`, and each reference as a relationship to `type` (spec p2/40 D6). */
export function grantBody(
  type: string,
  attributes: Readonly<Record<string, unknown>>,
  references: Readonly<Record<string, { readonly type: string; readonly id: string }>> = {},
  id?: string,
): unknown {
  const relationships = Object.fromEntries(
    Object.entries(references).map(([field, target]) => [field, { data: { type: target.type, id: target.id } }]),
  );
  return {
    data: {
      type,
      ...(id === undefined ? {} : { id }),
      attributes,
      ...(Object.keys(relationships).length === 0 ? {} : { relationships }),
    },
  };
}

export interface CatalogEntry {
  readonly name: string;
  readonly displayName: string;
  readonly description: string;
  readonly category: string;
  readonly sortOrder: number;
  readonly platformOnly: boolean;
  readonly dataActions: readonly string[];
}

export function toEntry(resource: JsonApiResource): CatalogEntry {
  const a = resource.attributes;
  return {
    name: str(a.name),
    displayName: str(a.displayName) || str(a.name),
    description: str(a.description),
    category: str(a.category),
    sortOrder: typeof a.sortOrder === 'number' ? a.sortOrder : 0,
    platformOnly: a.platformOnly === true,
    dataActions: Array.isArray(a.dataActions) ? a.dataActions.filter((x): x is string => typeof x === 'string') : [],
  };
}

export interface CatalogGroup {
  readonly category: string;
  readonly entries: readonly CatalogEntry[];
}

/** The grantable entries (not `platformOnly`) by category, each in `sortOrder` then name. */
export function groupCatalog(entries: readonly CatalogEntry[]): CatalogGroup[] {
  const sorted = entries
    .filter((entry) => !entry.platformOnly)
    .sort((a, b) => a.sortOrder - b.sortOrder || a.name.localeCompare(b.name));
  const groups = new Map<string, CatalogEntry[]>();
  for (const entry of sorted) {
    groups.set(entry.category, [...(groups.get(entry.category) ?? []), entry]);
  }
  return [...groups].map(([category, grouped]) => ({ category, entries: grouped }));
}

/** One write of a Save, in order. */
export type Write =
  | { readonly kind: 'create'; readonly collection: string; readonly body: unknown }
  | { readonly kind: 'update'; readonly collection: string; readonly id: string; readonly body: unknown }
  | { readonly kind: 'delete'; readonly collection: string; readonly id: string };

// ---- System permissions ------------------------------------------------------------------------

/** Permission name → grant id, from the profile's system grant rows. */
export function systemRows(rows: readonly JsonApiResource[]): Map<string, string> {
  return new Map(rows.map((row) => [str(row.attributes.permissionName), row.id]));
}

/** The system tab's Save: a create per newly checked name, a delete per unchecked one. */
export function systemWrites(profile: string, rows: ReadonlyMap<string, string>, draft: ReadonlySet<string>): Write[] {
  const writes: Write[] = [];
  for (const name of [...draft].sort()) {
    if (!rows.has(name)) {
      writes.push({
        kind: 'create',
        collection: SYSTEM_GRANTS,
        body: grantBody(SYSTEM_GRANTS, { permissionName: name }, { profileId: { type: PROFILES, id: profile } }),
      });
    }
  }
  for (const [name, id] of [...rows].sort(([a], [b]) => a.localeCompare(b))) {
    if (!draft.has(name)) {
      writes.push({ kind: 'delete', collection: SYSTEM_GRANTS, id });
    }
  }
  return writes;
}

// ---- Object permissions ------------------------------------------------------------------------

export interface ObjectRow {
  readonly id: string;
  readonly flags: Flags;
}

export function flagsOf(attributes: Readonly<Record<string, unknown>>): Flags {
  return {
    canRead: attributes.canRead === true,
    canCreate: attributes.canCreate === true,
    canEdit: attributes.canEdit === true,
    canDelete: attributes.canDelete === true,
  };
}

export const anyFlag = (flags: Flags): boolean => ACTIONS.some((action) => flags[action]);
const sameFlags = (a: Flags, b: Flags): boolean => ACTIONS.every((action) => a[action] === b[action]);

/** Collection id → its object grant, from the profile's rows. */
export function objectRows(rows: readonly JsonApiResource[]): Map<string, ObjectRow> {
  return new Map(rows.map((row) => [refOf(row, 'collectionId'), { id: row.id, flags: flagsOf(row.attributes) }]));
}

/**
 * The object tab's Save: a create for a collection with a flag and no grant, a `PATCH` for a
 * changed grant, a delete for a grant whose four flags are cleared (no row means no grant).
 */
export function objectWrites(
  profile: string,
  rows: ReadonlyMap<string, ObjectRow>,
  draft: ReadonlyMap<string, Flags>,
): Write[] {
  const writes: Write[] = [];
  for (const [collection, flags] of draft) {
    const row = rows.get(collection);
    if (row === undefined) {
      if (anyFlag(flags)) {
        writes.push({
          kind: 'create',
          collection: OBJECT_GRANTS,
          body: grantBody(
            OBJECT_GRANTS,
            { ...flags },
            {
              profileId: { type: PROFILES, id: profile },
              collectionId: { type: COLLECTIONS, id: collection },
            },
          ),
        });
      }
    } else if (!anyFlag(flags)) {
      writes.push({ kind: 'delete', collection: OBJECT_GRANTS, id: row.id });
    } else if (!sameFlags(flags, row.flags)) {
      writes.push({
        kind: 'update',
        collection: OBJECT_GRANTS,
        id: row.id,
        body: grantBody(OBJECT_GRANTS, { ...flags }, {}, row.id),
      });
    }
  }
  return writes;
}

/**
 * Where an action on a data collection comes from besides the profile's own grant: the held
 * catalog entry whose `dataActions` name it (spec p2/04 → Access model, step 3), or null.
 */
export function heldVia(
  action: Action,
  held: ReadonlySet<string>,
  catalog: readonly CatalogEntry[],
): CatalogEntry | null {
  return catalog.find((entry) => held.has(entry.name) && entry.dataActions.includes(DATA_ACTION[action])) ?? null;
}

// ---- Field permissions -------------------------------------------------------------------------

export interface FieldRow {
  readonly id: string;
  readonly visibility: Visibility;
}

export function visibilityOf(value: unknown): Visibility {
  return VISIBILITIES.find((v) => v === value) ?? 'VISIBLE';
}

/** Field id → its field grant, from the profile's rows. */
export function fieldRows(rows: readonly JsonApiResource[]): Map<string, FieldRow> {
  return new Map(
    rows.map((row) => [refOf(row, 'fieldId'), { id: row.id, visibility: visibilityOf(row.attributes.visibility) }]),
  );
}

/** The field tab's Save: `VISIBLE` is no row, so setting it back deletes the grant. */
export function fieldWrites(
  profile: string,
  rows: ReadonlyMap<string, FieldRow>,
  draft: ReadonlyMap<string, Visibility>,
): Write[] {
  const writes: Write[] = [];
  for (const [field, visibility] of draft) {
    const row = rows.get(field);
    if (row === undefined) {
      if (visibility !== 'VISIBLE') {
        writes.push({
          kind: 'create',
          collection: FIELD_GRANTS,
          body: grantBody(
            FIELD_GRANTS,
            { visibility },
            {
              profileId: { type: PROFILES, id: profile },
              fieldId: { type: 'fields', id: field },
            },
          ),
        });
      }
    } else if (visibility === 'VISIBLE') {
      writes.push({ kind: 'delete', collection: FIELD_GRANTS, id: row.id });
    } else if (visibility !== row.visibility) {
      writes.push({
        kind: 'update',
        collection: FIELD_GRANTS,
        id: row.id,
        body: grantBody(FIELD_GRANTS, { visibility }, {}, row.id),
      });
    }
  }
  return writes;
}

// ---- Copy --------------------------------------------------------------------------------------

/** The grant creates that give `copy` the source's system, object and field grants (C6). */
export function copyWrites(
  copy: string,
  system: readonly JsonApiResource[],
  objects: readonly JsonApiResource[],
  fields: readonly JsonApiResource[],
): Write[] {
  const profileId = { type: PROFILES, id: copy };
  return [
    ...system.map(
      (row): Write => ({
        kind: 'create',
        collection: SYSTEM_GRANTS,
        body: grantBody(SYSTEM_GRANTS, { permissionName: str(row.attributes.permissionName) }, { profileId }),
      }),
    ),
    ...objects.map(
      (row): Write => ({
        kind: 'create',
        collection: OBJECT_GRANTS,
        body: grantBody(
          OBJECT_GRANTS,
          { ...flagsOf(row.attributes) },
          {
            profileId,
            collectionId: { type: COLLECTIONS, id: refOf(row, 'collectionId') },
          },
        ),
      }),
    ),
    ...fields.map(
      (row): Write => ({
        kind: 'create',
        collection: FIELD_GRANTS,
        body: grantBody(
          FIELD_GRANTS,
          { visibility: visibilityOf(row.attributes.visibility) },
          {
            profileId,
            fieldId: { type: 'fields', id: refOf(row, 'fieldId') },
          },
        ),
      }),
    ),
  ];
}

/** The wizard's Authorization step: one object grant create per profile with a flag set (R15). */
export function wizardGrantWrites(
  collection: string,
  chosen: ReadonlyMap<string, Flags>,
): { readonly profile: string; readonly body: unknown }[] {
  return [...chosen]
    .filter(([, flags]) => anyFlag(flags))
    .map(([profile, flags]) => ({
      profile,
      body: grantBody(
        OBJECT_GRANTS,
        { ...flags },
        { profileId: { type: PROFILES, id: profile }, collectionId: { type: COLLECTIONS, id: collection } },
      ),
    }));
}
