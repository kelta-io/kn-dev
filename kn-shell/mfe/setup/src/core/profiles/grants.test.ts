import type { JsonApiResource } from '@kn/sdk';
import { describe, expect, it } from 'vitest';
import {
  type CatalogEntry,
  copyWrites,
  fieldRows,
  fieldWrites,
  groupCatalog,
  heldVia,
  NO_FLAGS,
  objectRows,
  objectWrites,
  refOf,
  systemRows,
  systemWrites,
  toEntry,
  wizardGrantWrites,
} from './grants.ts';

const P = 'profile-1';

const row = (
  type: string,
  id: string,
  attributes: Record<string, unknown>,
  relationships: Record<string, string> = {},
): JsonApiResource =>
  ({
    type,
    id,
    attributes,
    relationships: Object.fromEntries(
      Object.entries(relationships).map(([field, target]) => [field, { data: { type: 'x', id: target } }]),
    ),
  }) as JsonApiResource;

const entry = (name: string, category: string, sortOrder: number, extra: Partial<CatalogEntry> = {}): CatalogEntry => ({
  name,
  displayName: name,
  description: '',
  category,
  sortOrder,
  platformOnly: false,
  dataActions: [],
  ...extra,
});

describe('profile grants', () => {
  it('reads a reference from its relationship, else from its attribute', () => {
    expect(refOf(row('g', '1', {}, { collectionId: 'c1' }), 'collectionId')).toBe('c1');
    expect(refOf(row('g', '1', { collectionId: 'c2' }), 'collectionId')).toBe('c2');
    expect(refOf(row('g', '1', {}), 'collectionId')).toBe('');
  });

  it('groups the grantable catalog by category in sortOrder, without platformOnly entries', () => {
    const groups = groupCatalog([
      entry('B', 'Data', 2),
      entry('MANAGE_TENANTS', 'Platform', 0, { platformOnly: true }),
      entry('A', 'Admin', 5),
      entry('C', 'Data', 1),
    ]);
    expect(groups.map((g) => [g.category, g.entries.map((e) => e.name)])).toEqual([
      ['Data', ['C', 'B']],
      ['Admin', ['A']],
    ]);
    expect(toEntry(row('permissions', 'x', { name: 'API_ACCESS', dataActions: ['read', 3] })).dataActions).toEqual([
      'read',
    ]);
  });

  it('saves system permissions as a create per new name and a delete per revoked one', () => {
    const rows = systemRows([
      row('profile-system-permissions', 'g1', { permissionName: 'API_ACCESS' }),
      row('profile-system-permissions', 'g2', { permissionName: 'VIEW_SETUP' }),
    ]);
    const writes = systemWrites(P, rows, new Set(['API_ACCESS', 'MANAGE_LISTVIEWS']));
    expect(writes).toEqual([
      {
        kind: 'create',
        collection: 'profile-system-permissions',
        body: {
          data: {
            type: 'profile-system-permissions',
            attributes: { permissionName: 'MANAGE_LISTVIEWS' },
            relationships: { profileId: { data: { type: 'profiles', id: P } } },
          },
        },
      },
      { kind: 'delete', collection: 'profile-system-permissions', id: 'g2' },
    ]);
    expect(systemWrites(P, rows, new Set(['API_ACCESS', 'VIEW_SETUP']))).toEqual([]);
  });

  it('saves object permissions: create, change, and delete when every flag is cleared', () => {
    const rows = objectRows([
      row('profile-object-permissions', 'o1', { canRead: true, canCreate: true }, { collectionId: 'c1' }),
      row('profile-object-permissions', 'o2', { canRead: true }, { collectionId: 'c2' }),
    ]);
    const writes = objectWrites(
      P,
      rows,
      new Map([
        ['c1', NO_FLAGS],
        ['c2', { ...NO_FLAGS, canRead: true, canEdit: true }],
        ['c3', { ...NO_FLAGS, canDelete: true }],
        ['c4', NO_FLAGS],
      ]),
    );
    expect(writes.map((w) => [w.kind, 'id' in w ? w.id : null])).toEqual([
      ['delete', 'o1'],
      ['update', 'o2'],
      ['create', null],
    ]);
    expect(writes[1]).toMatchObject({
      body: { data: { id: 'o2', attributes: { canRead: true, canCreate: false, canEdit: true, canDelete: false } } },
    });
    expect(writes[2]).toMatchObject({
      body: {
        data: {
          relationships: { profileId: { data: { id: P } }, collectionId: { data: { type: 'collections', id: 'c3' } } },
        },
      },
    });
    // An unchanged grant writes nothing.
    expect(objectWrites(P, rows, new Map([['c2', { ...NO_FLAGS, canRead: true }]]))).toEqual([]);
  });

  it('saves field permissions; Visible is no row', () => {
    const rows = fieldRows([
      row('profile-field-permissions', 'f1', { visibility: 'HIDDEN' }, { fieldId: 'x1' }),
      row('profile-field-permissions', 'f2', { visibility: 'READ_ONLY' }, { fieldId: 'x2' }),
    ]);
    const writes = fieldWrites(
      P,
      rows,
      new Map([
        ['x1', 'VISIBLE'],
        ['x2', 'HIDDEN'],
        ['x3', 'READ_ONLY'],
        ['x4', 'VISIBLE'],
      ]),
    );
    expect(writes.map((w) => [w.kind, 'id' in w ? w.id : null])).toEqual([
      ['delete', 'f1'],
      ['update', 'f2'],
      ['create', null],
    ]);
  });

  it('copies every grant of the source as a create on the copy', () => {
    const writes = copyWrites(
      'copy',
      [row('profile-system-permissions', 's', { permissionName: 'API_ACCESS' })],
      [row('profile-object-permissions', 'o', { canRead: true }, { collectionId: 'c1' })],
      [row('profile-field-permissions', 'f', { visibility: 'HIDDEN' }, { fieldId: 'x1' })],
    );
    expect(writes.map((w) => [w.kind, w.collection])).toEqual([
      ['create', 'profile-system-permissions'],
      ['create', 'profile-object-permissions'],
      ['create', 'profile-field-permissions'],
    ]);
    expect(writes.every((w) => JSON.stringify(w).includes('"id":"copy"'))).toBe(true);
    expect(writes[1]).toMatchObject({ body: { data: { attributes: { canRead: true, canCreate: false } } } });
  });

  it('names the held catalog entry an action comes from', () => {
    const catalog = [entry('VIEW_ALL_DATA', 'Data', 1, { displayName: 'View All Data', dataActions: ['read'] })];
    expect(heldVia('canRead', new Set(['VIEW_ALL_DATA']), catalog)?.displayName).toBe('View All Data');
    expect(heldVia('canEdit', new Set(['VIEW_ALL_DATA']), catalog)).toBeNull();
    expect(heldVia('canRead', new Set(), catalog)).toBeNull();
  });

  it('the wizard writes one grant per profile with a flag', () => {
    const writes = wizardGrantWrites(
      'c1',
      new Map([
        ['p1', { ...NO_FLAGS, canRead: true }],
        ['p2', NO_FLAGS],
      ]),
    );
    expect(writes.map((w) => w.profile)).toEqual(['p1']);
  });
});
