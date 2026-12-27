/**
 * P2.42 — the tree suites' fixture (kn-dev spec specs/p2/42-tree.md; tests in ../tests/tree/).
 * Not a test file. Generic data only (rule 0): a folder tree and its documents.
 *
 *   <p>_folders (name, state; parentFolder: LOOKUP → folders, hierarchical)
 *   <p>_documents (title, code; folder: LOOKUP → folders)
 *
 *   Archive (closed)
 *   Projects ─ Alpha ─ Beta (closed) ─ [Budget]
 *            │       └ [Plan]
 *            └ [Notes]
 *
 * A `ui-hierarchies` row names the two levels: `folder` (recursive on parentFolder, status
 * `state`, search `name`) and `document` (under `folder` by `folder`, search `title`, `code`).
 * `treeView` places a `kn.tree` in a published view whose `selected` state entry the tree
 * writes; a test reads the selection off the tree (`aria-selected`) and the stored state.
 */
import { api, type Collection, type DataFactory, eventually, expect, isRecord, tenantPath, uniqueName } from './ui';
import type { APIRequestContext, Page, Request } from '@playwright/test';
import { wire } from '../../support/wire';

export interface TreeFixture {
  readonly folders: Collection;
  readonly documents: Collection;
  /** Record ids by label. */
  readonly ids: Readonly<Record<string, string>>;
  /** Field ids of `folders`, by name. */
  readonly fieldIds: Readonly<Record<string, string>>;
  readonly hierarchy: string;
}

function dataOf(body: Record<string, unknown>): Record<string, unknown> {
  return isRecord(body.data) ? body.data : {};
}

/** `POST /api/fields`; a LOOKUP names its target as the `referenceCollectionId` relationship. */
async function field(
  request: APIRequestContext,
  collection: Collection,
  attributes: Record<string, unknown>,
  target?: Collection,
): Promise<string> {
  const reply = await api(request, 'POST', '/api/fields', {
    data: {
      type: 'fields',
      attributes: { displayName: String(attributes.name), ...attributes },
      relationships: {
        collectionId: { data: { type: 'collections', id: collection.id } },
        ...(target === undefined ? {} : { referenceCollectionId: { data: { type: 'collections', id: target.id } } }),
      },
    },
  });
  expect(reply.status, `field ${String(attributes.name)}: ${reply.text.slice(0, 300)}`).toBe(201);
  return String(dataOf(reply.body).id);
}

export function treeLevels(fixture: Pick<TreeFixture, 'folders' | 'documents'>): unknown[] {
  return [
    { key: 'folder', collection: fixture.folders.name, recursive: 'parentFolder', label: 'name', searchFields: ['name'], status: 'state', sort: 'name' },
    { key: 'document', collection: fixture.documents.name, parent: { level: 'folder', field: 'folder' }, label: 'title', searchFields: ['title', 'code'], sort: 'title' },
  ];
}

/**
 * The two collections, their records and the `ui-hierarchies` row. Collections are the data
 * factory's to remove; `dropTree` removes the hierarchy row. `documents: false` grants no read on
 * the documents collection (R6).
 */
export async function makeTree(
  request: APIRequestContext,
  data: DataFactory,
  options: { readonly readDocuments?: boolean } = {},
): Promise<TreeFixture> {
  const prefix = uniqueName('acc_p242');
  const folders = await data.defineCollection(
    { name: `${prefix}_folders`, displayName: 'Folders', displayField: 'name', fields: [{ name: 'name', type: 'STRING', required: true }] },
    { recordAccess: { canRead: true, canCreate: true, canEdit: true } },
  );
  const fieldIds: Record<string, string> = {
    state: await field(request, folders, { name: 'state', fieldType: 'STRING' }),
    parentFolder: await field(request, folders, { name: 'parentFolder', fieldType: 'LOOKUP', relationshipName: 'Parent folder', hierarchical: true }, folders),
  };
  const documents = await data.defineCollection(
    {
      name: `${prefix}_documents`,
      displayName: 'Documents',
      displayField: 'title',
      fields: [{ name: 'title', type: 'STRING', required: true }, { name: 'code', type: 'STRING' }],
    },
    { recordAccess: options.readDocuments === false ? { canCreate: true } : { canRead: true, canCreate: true, canEdit: true } },
  );
  await field(request, documents, { name: 'folder', fieldType: 'LOOKUP', relationshipName: 'Folder' }, folders);
  const definition = await api(request, 'GET', `/api/collections/${folders.id}`);
  expect(definition.status).toBe(200);
  const attributes = dataOf(definition.body).attributes;
  const absent = wire(String(isRecord(attributes) ? attributes.idPrefix : ''), crypto.randomUUID());
  await eventually(`${folders.name} serves the tree operators`, async () =>
    (await api(request, 'GET', `/api/${folders.name}?filter[parentFolder][descendantOf]=${absent}`)).status === 200);

  const ids: Record<string, string> = {};
  const folder = async (label: string, parent: string | null, state?: string) => {
    ids[label] = await data.createRecord(folders, { name: label, ...(state === undefined ? {} : { state }) });
    if (parent !== null) {
      const reply = await api(request, 'PATCH', `/api/${folders.name}/${ids[label]}`, {
        data: { type: folders.name, id: ids[label], relationships: { parentFolder: { data: { type: folders.name, id: ids[parent] } } } },
      });
      expect(reply.status, `parent of ${label}: ${reply.text.slice(0, 300)}`).toBe(200);
    }
  };
  await folder('Archive', null, 'closed');
  await folder('Projects', null);
  await folder('Alpha', 'Projects');
  await folder('Beta', 'Alpha', 'closed');
  const doc = async (label: string, parent: string, code: string) => {
    const reply = await api(request, 'POST', `/api/${documents.name}`, {
      data: {
        type: documents.name,
        attributes: { title: label, code },
        relationships: { folder: { data: { type: folders.name, id: ids[parent] } } },
      },
    });
    expect(reply.status, `document ${label}: ${reply.text.slice(0, 300)}`).toBe(201);
    ids[label] = String(dataOf(reply.body).id);
  };
  if (options.readDocuments !== false) {
    await doc('Plan', 'Alpha', 'PLN-1');
    await doc('Notes', 'Projects', 'NTS-7');
    await doc('Budget', 'Beta', 'BGT-2');
  }

  const hierarchy = `acc-tree-${prefix.slice(-10).replace(/[^a-z0-9]/g, '')}`;
  const made = await api(request, 'POST', '/api/ui-hierarchies', {
    data: { type: 'ui-hierarchies', attributes: { name: hierarchy, displayName: 'Library', levels: treeLevels({ folders, documents }) } },
  });
  expect(made.status, `ui-hierarchies ${hierarchy}: ${made.text.slice(0, 300)}`).toBe(201);
  await eventually(`ui-hierarchies ${hierarchy} reads back`, async () => {
    const reply = await api(request, 'GET', `/api/ui-hierarchies?filter[name][eq]=${hierarchy}`);
    return reply.status === 200 && Array.isArray(reply.body.data) && reply.body.data.length === 1;
  });
  return { folders, documents, ids, fieldIds, hierarchy };
}

export async function dropTree(request: APIRequestContext, fixture: TreeFixture | null): Promise<void> {
  if (fixture === null) return;
  const reply = await api(request, 'GET', `/api/ui-hierarchies?filter[name][eq]=${fixture.hierarchy}`);
  for (const row of Array.isArray(reply.body.data) ? reply.body.data.filter(isRecord) : []) {
    const removed = await api(request, 'DELETE', `/api/ui-hierarchies/${String(row.id)}`);
    expect([204, 404], 'owned hierarchy cleanup').toContain(removed.status);
  }
}

export interface TreeView {
  readonly id: string;
  readonly name: string;
}

/** A published view of a heading and one `kn.tree` (`props`) whose selection goes to the state entry `selected`. */
export async function treeView(request: APIRequestContext, fixture: TreeFixture, props: Record<string, unknown> = {}): Promise<TreeView> {
  const name = `acc.tree-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 8)}`;
  const made = await api(request, 'POST', '/api/ui-views', {
    data: {
      type: 'ui-views',
      attributes: {
        name,
        displayName: 'Tree view',
        active: true,
        published: true,
        requiredPermission: null,
        definition: {
          schemaVersion: 1,
          state: { selected: { schema: { type: ['string', 'null'], maxLength: 200 }, default: null } },
          sources: {},
          actions: {},
          nodes: [
            {
              kind: 'component',
              id: 'heading',
              type: 'kn.page-header',
              componentVersion: '1.0.0',
              props: { title: 'Tree view' },
              slots: {},
              events: {},
            },
            {
              kind: 'component',
              id: 'library',
              type: 'kn.tree',
              componentVersion: '1.0.0',
              props: { hierarchy: fixture.hierarchy, state: 'selected', ...props },
              slots: {},
              events: {},
            },
          ],
        },
      },
    },
  });
  expect(made.status, `tree view: ${made.text.slice(0, 300)}`).toBe(201);
  return { id: String(dataOf(made.body).id), name };
}

export async function dropView(request: APIRequestContext, view: TreeView | null): Promise<void> {
  if (view === null) return;
  const removed = await api(request, 'DELETE', `/api/ui-views/${view.id}`);
  expect([204, 404], 'owned view cleanup').toContain(removed.status);
}

/** A published view of one create form (`kn.record-form`) with `props` and `slots` added; `dropView` removes it. */
export async function formView(request: APIRequestContext, collection: string, props: Record<string, unknown> = {}, slots: Record<string, unknown> = {}): Promise<TreeView> {
  const name = `acc.form-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 8)}`;
  const made = await api(request, 'POST', '/api/ui-views', { data: { type: 'ui-views', attributes: {
    name, displayName: 'Acceptance form', active: true, published: true, requiredPermission: null,
    definition: { schemaVersion: 1, state: {}, sources: {}, actions: {}, nodes: [{
      kind: 'component', id: 'form', type: 'kn.record-form', componentVersion: '1.7.0',
      props: { collection, routes: { list: 'core.app.records', detail: 'core.app.record' }, ...props }, slots, events: {},
    }] },
  } } });
  expect(made.status, `form view: ${made.text.slice(0, 300)}`).toBe(201);
  return { id: String((made.body.data as { id: unknown }).id), name };
}

export function viewPath(view: TreeView): string {
  return tenantPath(`/app/views/${encodeURIComponent(view.name)}`);
}

/** The view's tree: the block's test id is the node id's, then `-tree` (the view registry). */
export function treeOf(page: Page) {
  return page.getByRole('tree');
}

export function node(page: Page, label: string) {
  return treeOf(page).getByRole('treeitem', { name: new RegExp(label) });
}

/** Every records request the page sends to `collection`, in order. */
export function recordReads(page: Page, collection: string): Request[] {
  const seen: Request[] = [];
  page.on('request', (request) => {
    const url = new URL(request.url());
    if (request.method() === 'GET' && url.pathname.endsWith(`/api/${collection}`)) seen.push(request);
  });
  return seen;
}

/** The signed-in user's `ui.tree.state` value (R25), or null. */
export async function storedTreeState(request: APIRequestContext): Promise<Record<string, unknown> | null> {
  const reply = await api(request, 'GET', '/api/me/setting-values?filter[key]=ui.tree.state');
  const row = Array.isArray(reply.body.data)
    ? reply.body.data.filter(isRecord).find((item) => isRecord(item.attributes) && item.attributes.key === 'ui.tree.state')
    : undefined;
  const value = isRecord(row) && isRecord(row.attributes) ? row.attributes.value : undefined;
  return isRecord(value) ? value : null;
}

export async function clearTreeState(request: APIRequestContext): Promise<void> {
  const reply = await api(request, 'GET', '/api/me/setting-values?filter[key]=ui.tree.state');
  for (const row of Array.isArray(reply.body.data) ? reply.body.data.filter(isRecord) : []) {
    if (!isRecord(row.attributes) || row.attributes.key !== 'ui.tree.state') continue;
    const removed = await api(request, 'DELETE', `/api/me/setting-values/${String(row.id)}`);
    expect([204, 404], 'tree state cleanup').toContain(removed.status);
  }
}
