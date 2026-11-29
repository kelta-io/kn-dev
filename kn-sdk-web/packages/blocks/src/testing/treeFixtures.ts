/** A sample tree for `kn.tree`'s tests and stories (kn-dev spec p2/42): generic data only (rule 0). */
import type { CollectionSchema, RecordResource } from '@kn/sdk';
import type { TreeLevel } from '../tree/levels.ts';
import { createFakeServer, FAKE_SLUG, type FakeServer, type FakeServerOptions } from './fakeServer.ts';
import { AUDIT, FIELD_TYPES, field } from './fixtures.ts';

export const FOLDERS: CollectionSchema = {
  name: 'folders',
  displayName: 'Folders',
  systemCollection: false,
  kind: 'data',
  tenancy: 'tenant',
  readOnly: false,
  displayField: 'name',
  fields: [
    ...AUDIT,
    field('name', 'STRING', { required: true }),
    field('state', 'STRING'),
    field('parentFolder', 'LOOKUP', {
      reference: { target: 'folders', targetField: 'id', relationshipType: 'LOOKUP', relationshipName: null },
      hierarchical: true,
    }),
  ],
};

export const DOCUMENTS: CollectionSchema = {
  name: 'documents',
  displayName: 'Documents',
  systemCollection: false,
  kind: 'data',
  tenancy: 'tenant',
  readOnly: false,
  displayField: 'title',
  fields: [
    ...AUDIT,
    field('title', 'STRING', { required: true }),
    field('code', 'STRING'),
    field('folder', 'LOOKUP', {
      reference: { target: 'folders', targetField: 'id', relationshipType: 'LOOKUP', relationshipName: null },
    }),
  ],
};

const HIERARCHIES: CollectionSchema = {
  name: 'ui-hierarchies',
  displayName: 'Trees',
  systemCollection: true,
  kind: 'config',
  tenancy: 'tenant',
  readOnly: false,
  displayField: 'name',
  fields: [field('name', 'STRING'), field('displayName', 'STRING'), field('levels', 'JSON')],
};

export const LIBRARY_LEVELS: readonly TreeLevel[] = [
  { key: 'folder', collection: 'folders', recursive: 'parentFolder', label: 'name', status: 'state' },
  {
    key: 'document',
    collection: 'documents',
    parent: { level: 'folder', field: 'folder' },
    label: 'title',
    searchFields: ['title', 'code'],
  },
];

function record(
  type: string,
  id: string,
  attributes: Record<string, unknown>,
  links: Record<string, { type: string; id: string } | null> = {},
): RecordResource {
  return {
    type,
    id,
    attributes,
    relationships: Object.fromEntries(Object.entries(links).map(([name, data]) => [name, { data }])),
    links: { self: `/${FAKE_SLUG}/api/${type}/${id}` },
  };
}

const folder = (id: string, name: string, parent: string | null, state = 'open') =>
  record('folders', id, { name, state }, { parentFolder: parent === null ? null : { type: 'folders', id: parent } });
const doc = (id: string, title: string, parent: string, code = '') =>
  record('documents', id, { title, code }, { folder: { type: 'folders', id: parent } });

export const FOLDER_RECORDS: readonly RecordResource[] = [
  folder('f1', 'Archive', null, 'closed'),
  folder('f2', 'Projects', null),
  folder('f3', 'Alpha', 'f2'),
  folder('f4', 'Beta', 'f3', 'closed'),
];

export const DOCUMENT_RECORDS: readonly RecordResource[] = [
  doc('d1', 'Plan', 'f3', 'PLN-1'),
  doc('d2', 'Notes', 'f2', 'NTS-7'),
  doc('d3', 'Budget', 'f4', 'BGT-2'),
];

export function hierarchyRecord(name: string, levels: readonly TreeLevel[], displayName = 'Library'): RecordResource {
  return record('ui-hierarchies', `h-${name}`, { name, displayName, levels });
}

type TreeServerOverrides = Partial<FakeServerOptions> & {
  readonly folders?: readonly RecordResource[];
  readonly documents?: readonly RecordResource[];
};

/** A fake server with the library tree; `folders` and `documents` override the records. */
export function treeServer(overrides: TreeServerOverrides = {}): FakeServer {
  return createFakeServer(treeServerOptions(overrides));
}

/** `treeServer`'s options, for `renderCoreView`, which builds the server itself. */
export function treeServerOptions(overrides: TreeServerOverrides = {}): FakeServerOptions {
  const { folders = FOLDER_RECORDS, documents = DOCUMENT_RECORDS, ...rest } = overrides;
  return {
    collections: [
      { schema: FOLDERS, records: folders },
      { schema: DOCUMENTS, records: documents },
      { schema: HIERARCHIES, records: [hierarchyRecord('library', LIBRARY_LEVELS)] },
    ],
    fieldTypes: FIELD_TYPES,
    ...rest,
  };
}

/** `count` root folders named `Folder 00001`…, for the virtualization test and story. */
export function manyFolders(count: number): RecordResource[] {
  return Array.from({ length: count }, (_, index) =>
    folder(`m${index + 1}`, `Folder ${String(index + 1).padStart(5, '0')}`, null),
  );
}
