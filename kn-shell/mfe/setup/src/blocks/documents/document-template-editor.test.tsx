// `kn.document-template-editor` (kn-dev spec p6/12 C32, C33 → Test map).
import { screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it } from 'vitest';
import { type ApiHandler, type ApiRequest, apiError, jsonApi } from '../../../../../src/testing/shell.tsx';
import { renderBlock } from '../../testing.tsx';
import { DocumentTemplateEditor } from './DocumentTemplateEditor.tsx';
import { BLOCK_TYPES, newBlock } from './model.ts';

const ID = '0190a000-0000-7000-8000-00000000d001';

const text = (value: string) => ({ type: 'text', text: value });

// Every block type of C4, nested where a block holds blocks, with every member set.
const BODY = [
  { type: 'heading', level: 1, content: [text('Invoice '), { type: 'field', path: 'name' }], align: 'center' },
  {
    type: 'paragraph',
    content: [
      { type: 'field', path: 'total', format: { kind: 'currency', currency: 'EUR' }, marks: ['bold'] },
      { type: 'lineBreak' },
      { type: 'generatedAt', format: { kind: 'date', dateForm: 'long' } },
    ],
  },
  { type: 'list', ordered: true, items: [{ content: [text('One')] }] },
  {
    type: 'fields',
    columns: 2,
    rows: [{ label: [text('Customer')], value: [{ type: 'field', path: 'customer.name' }] }],
  },
  {
    type: 'table',
    source: 'lines',
    columns: [{ header: [text('Product')], cell: [{ type: 'field', path: 'product' }], width: 2, align: 'start' }],
    sort: [{ path: 'product', direction: 'asc' }],
    where: { all: [{ path: 'quantity', op: 'gt', value: 0 }, { not: { path: 'product', op: 'isNull' } }] },
    empty: [text('None')],
    footer: [{ cells: [{ content: [{ type: 'field', path: 'total' }], span: 1, align: 'end' }] }],
    stripes: true,
  },
  {
    type: 'columns',
    gap: 5,
    columns: [
      { width: 1, blocks: [{ type: 'image', asset: 'logo', width: { mm: 40 }, align: 'start' }] },
      { blocks: [{ type: 'richText', path: 'notes' }] },
    ],
  },
  {
    type: 'if',
    when: { any: [{ path: 'total', op: 'gte', value: 100 }] },
    // biome-ignore lint/suspicious/noThenProperty: `then` is the stored format's member (document-template.v1).
    then: [{ type: 'spacer', height: 4 }],
    else: [{ type: 'divider' }],
  },
  { type: 'pageBreak' },
];

const ITEM = {
  key: 'invoice',
  label: 'Invoice',
  collection: 'orders',
  active: true,
  page: { size: 'A4', orientation: 'portrait', margin: { top: 20, right: 15, bottom: 20, left: 15 } },
  style: { font: 'noto-sans', size: 10 },
  header: [{ type: 'paragraph', content: [{ type: 'pageNumber' }, text(' / '), { type: 'pageCount' }] }],
  body: BODY,
};

const field = (name: string, extra: Record<string, unknown> = {}) => ({
  name,
  displayName: name[0]?.toUpperCase() + name.slice(1),
  type: 'STRING',
  required: false,
  unique: false,
  immutable: false,
  isRelationship: false,
  description: null,
  systemMaintained: false,
  ...extra,
});

const schema = (name: string, fields: unknown[], extra: Record<string, unknown> = {}) =>
  jsonApi(200, {
    data: {
      type: 'collection-definitions',
      id: name,
      attributes: { name, displayName: name, systemCollection: false, readOnly: false, kind: 'data', fields, ...extra },
    },
  });

const SCHEMAS: Record<string, ApiHandler> = {
  'GET /api/collection-definitions/orders': () =>
    schema(
      'orders',
      [
        field('name'),
        field('total', { type: 'MONEY' }),
        field('notes', { type: 'RICH_TEXT' }),
        field('secret'),
        field('customer', { type: 'LOOKUP', isRelationship: true, reference: { target: 'customers' } }),
      ],
      { relatedLists: [{ collection: 'order-lines', field: 'order', displayName: 'Lines' }] },
    ),
  'GET /api/collection-definitions/customers': () => schema('customers', [field('name'), field('email')]),
  'GET /api/collection-definitions/order-lines': () =>
    schema('order-lines', [
      field('product'),
      field('quantity', { type: 'INTEGER' }),
      field('order', {
        type: 'MASTER_DETAIL',
        isRelationship: true,
        reference: { target: 'orders', relationshipName: 'lines' },
      }),
    ]),
};

const PAGE_IMAGE = 'data:image/png;base64,iVBORw0KGgo=';

const preview = (pageCount: number, values: { pointer: string; text: string }[] = []) =>
  jsonApi(200, {
    data: {
      type: 'document-previews',
      attributes: {
        pageCount,
        pages: [{ number: 1, width: 794, height: 1123, image: PAGE_IMAGE }],
        values,
        warnings: [],
      },
    },
  });

function api(overrides: Record<string, ApiHandler> = {}): Record<string, ApiHandler> {
  return {
    [`GET /api/document-templates/${ID}`]: () =>
      jsonApi(200, { data: { type: 'document-templates', id: ID, attributes: ITEM } }, { ETag: '"v1"' }),
    'GET /api/_search': () =>
      jsonApi(200, {
        data: [
          { type: 'orders', id: 'o1', meta: { label: 'Order 1' } },
          { type: 'customers', id: 'c1', meta: { label: 'Acme' } },
        ],
      }),
    ...SCHEMAS,
    ...overrides,
  };
}

const render = (overrides: Record<string, ApiHandler> = {}, options: Parameters<typeof renderBlock>[2] = {}) =>
  renderBlock(DocumentTemplateEditor, { template: ID }, { api: api(overrides), ...options });

const block = (pointer: string): HTMLElement => {
  const found = document.querySelector<HTMLElement>(`[data-testid="document-editor-block"][data-pointer="${pointer}"]`);
  if (found === null) throw new Error(`no block at ${pointer}`);
  return found;
};

const selectBlock = async (pointer: string) => {
  const [button] = within(block(pointer)).getAllByRole('button');
  if (button === undefined) throw new Error(`block ${pointer} has no button`);
  await userEvent.click(button);
};

const optionsOf = (select: HTMLElement): string[] =>
  [...(select as HTMLSelectElement).options].map((option) => option.value).filter((value) => value !== '');

const pickSample = async () => {
  await userEvent.type(screen.getByTestId('document-editor-sample-search'), 'Order');
  const sample = screen.getByTestId('document-editor-sample');
  await waitFor(() => expect(optionsOf(sample)).toEqual(['o1']));
  await userEvent.selectOptions(sample, 'o1');
};

const posts = (requests: readonly ApiRequest[]) =>
  requests.filter((request) => request.method === 'POST' && request.path === '/api/document-previews');

describe('kn.document-template-editor', () => {
  it('round_trips_every_block', async () => {
    const patches: ApiRequest[] = [];
    render({
      [`PATCH /api/document-templates/${ID}`]: (request) => {
        patches.push(request);
        const attributes = (request.body as { data: { attributes: object } }).data.attributes;
        return jsonApi(
          200,
          { data: { type: 'document-templates', id: ID, attributes: { ...ITEM, ...attributes } } },
          {
            ETag: '"v2"',
          },
        );
      },
    });
    // The canvas shows every block of the tree, nested ones inside their parent.
    await waitFor(() => expect(screen.getAllByTestId('document-editor-block')).toHaveLength(13));
    expect(screen.getByTestId('document-editor-save')).toBeDisabled();
    for (const type of BLOCK_TYPES) {
      await userEvent.click(screen.getByTestId(`document-editor-add-${type}`));
    }
    await userEvent.click(screen.getByTestId('document-editor-save'));
    await waitFor(() => expect(patches).toHaveLength(1));
    const sent = (patches[0] as ApiRequest).body as { data: { attributes: Record<string, unknown> } };
    // Only the changed member goes, with every loaded block unchanged and the new ones after them.
    expect(Object.keys(sent.data.attributes)).toEqual(['body']);
    expect(sent.data.attributes.body).toEqual([...BODY, ...BLOCK_TYPES.map((type) => newBlock(type))]);
    expect(patches[0]?.ifMatch).toBe('"v1"');
    await waitFor(() => expect(screen.queryByTestId('document-editor-dirty')).toBeNull());
  });

  it('offers_only_readable_fields', async () => {
    render({}, { fieldPermissions: { orders: { secret: 'HIDDEN' }, customers: { email: 'HIDDEN' } } });
    await waitFor(() => expect(screen.getAllByTestId('document-editor-block')).toHaveLength(13));
    await selectBlock('/body/0');
    const path = await screen.findByTestId('document-editor-field-path');
    // The binder's tree (kn-dev spec p8/40 R33): the collection's fields, then a reference's on expand.
    await userEvent.click(within(path).getByTestId('document-editor-field-path-chip'));
    const rows = () =>
      screen.getAllByRole('treeitem').map((row) => row.dataset.testid?.replace('field-binder-row-', ''));
    await userEvent.click(await screen.findByTestId('field-binder-toggle-customer'));
    await screen.findByTestId('field-binder-row-customer.name');
    expect(rows()).toEqual(expect.arrayContaining(['name', 'total', 'notes', 'customer', 'customer.name']));
    expect(rows()).not.toContain('secret');
    expect(rows()).not.toContain('customer.email');
    await userEvent.click(screen.getByTestId('field-binder-row-customer.name'));
    expect(await within(path).findByText(/customer.*name/i)).toBeInTheDocument();
    await selectBlock('/body/4');
    const source = await screen.findByTestId('document-editor-table-source');
    await waitFor(() => expect(optionsOf(source)).toEqual(['lines']));
  });

  it('previews_after_600_ms', async () => {
    const { requests } = render({ 'POST /api/document-previews': () => preview(1) });
    await waitFor(() => expect(screen.getAllByTestId('document-editor-block')).toHaveLength(13));
    await pickSample();
    // A burst of edits right after the pick: one preview, at least 600 ms after the last edit.
    await userEvent.click(screen.getByTestId('document-editor-add-divider'));
    // Before the click: the delay starts inside it, and a busy machine returns from it late.
    const lastEdit = Date.now();
    await userEvent.click(screen.getByTestId('document-editor-add-spacer'));
    expect(posts(requests)).toHaveLength(0);
    expect(await screen.findByTestId('document-editor-preview-page', {}, { timeout: 3000 })).toHaveAttribute(
      'src',
      PAGE_IMAGE,
    );
    const sent = posts(requests);
    expect(sent).toHaveLength(1);
    expect(Date.now() - lastEdit).toBeGreaterThanOrEqual(600);
    const { attributes } = (
      (sent[0] as ApiRequest).body as { data: { attributes: { definition: { body: unknown[] }; record: string } } }
    ).data;
    expect(attributes.record).toBe('o1');
    expect(attributes.definition.body).toHaveLength(BODY.length + 2);
    expect(screen.getByTestId('document-editor-preview-where')).toHaveTextContent('Page 1 of 1');
  });

  it('a_newer_preview_replaces_the_older', async () => {
    let release: (response: Response) => void = () => undefined;
    let calls = 0;
    const { requests } = render({
      'POST /api/document-previews': () => {
        calls += 1;
        if (calls === 1) return new Promise<Response>((resolve) => (release = resolve));
        return preview(2);
      },
    });
    await waitFor(() => expect(screen.getAllByTestId('document-editor-block')).toHaveLength(13));
    await pickSample();
    await waitFor(() => expect(posts(requests)).toHaveLength(1), { timeout: 3000 });
    // An edit while the first preview runs: the first request is aborted, the second answers.
    await userEvent.click(screen.getByTestId('document-editor-add-divider'));
    await waitFor(() => expect(posts(requests)).toHaveLength(2), { timeout: 3000 });
    expect(posts(requests)[0]?.signal?.aborted).toBe(true);
    await waitFor(() => expect(screen.getByTestId('document-editor-preview-where')).toHaveTextContent('Page 1 of 2'));
    // The older answer arriving late changes nothing.
    release(preview(1));
    await new Promise((resolve) => setTimeout(resolve, 50));
    expect(screen.getByTestId('document-editor-preview-where')).toHaveTextContent('Page 1 of 2');
  });

  it('shows_errors_at_their_blocks', async () => {
    render({
      'POST /api/document-previews': () =>
        jsonApi(400, {
          errors: [
            {
              status: '400',
              code: 'documentFormatInvalid',
              detail: 'A currency format needs a MONEY field.',
              source: { pointer: '/data/attributes/definition/body/1/content/0/format' },
            },
          ],
        }),
      [`PATCH /api/document-templates/${ID}`]: () =>
        jsonApi(400, {
          errors: [
            {
              status: '400',
              code: 'documentPathUnknown',
              detail: 'No field quantity2 on order-lines.',
              source: { pointer: '/data/attributes/body/4/columns/0/cell/0/path' },
            },
          ],
        }),
    });
    await waitFor(() => expect(screen.getAllByTestId('document-editor-block')).toHaveLength(13));
    // A refused save marks its block, and the block's form shows the message.
    await userEvent.click(screen.getByTestId('document-editor-add-divider'));
    await userEvent.click(screen.getByTestId('document-editor-save'));
    await waitFor(() => expect(block('/body/4')).toHaveAttribute('data-problem', 'true'));
    expect(block('/body/0')).not.toHaveAttribute('data-problem');
    await selectBlock('/body/4');
    expect(within(screen.getByTestId('document-editor-inspector')).getAllByRole('alert')[0]).toHaveTextContent(
      'No field quantity2 on order-lines.',
    );
    // A refused preview marks its block too.
    await pickSample();
    await waitFor(() => expect(block('/body/1')).toHaveAttribute('data-problem', 'true'), { timeout: 3000 });
    await selectBlock('/body/1');
    expect(screen.getByTestId('document-editor-inspector')).toHaveTextContent('A currency format needs a MONEY field.');
  });

  it('undoes, keeps the draft over a reload, and answers a conflict (p8/45)', async () => {
    let label = 'Theirs';
    let etag = '"v1"';
    const saves: [string | null, object][] = [];
    const overrides: Record<string, ApiHandler> = {
      [`GET /api/document-templates/${ID}`]: () =>
        jsonApi(200, { data: { type: 'document-templates', id: ID, attributes: { ...ITEM, label } } }, { ETag: etag }),
      [`PATCH /api/document-templates/${ID}`]: (request) => {
        const { attributes } = (request.body as { data: { attributes: object } }).data;
        saves.push([request.ifMatch ?? null, attributes]);
        if (request.ifMatch !== etag) return apiError(409, 'STALE_WRITE', 'Another version was saved.');
        return jsonApi(
          200,
          { data: { type: 'document-templates', id: ID, attributes: { ...ITEM, label, ...attributes } } },
          { ETag: '"v3"' },
        );
      },
    };
    const blocks = (count: number) =>
      waitFor(() => expect(screen.getAllByTestId('document-editor-block')).toHaveLength(count));
    const first = render(overrides);
    await blocks(13);
    await userEvent.click(screen.getByTestId('document-editor-add-divider'));
    await blocks(14);
    await userEvent.click(screen.getByTestId('kn-edit-undo'));
    await blocks(13);
    expect(screen.queryByTestId('document-editor-dirty')).toBeNull();
    await userEvent.click(screen.getByTestId('kn-edit-redo'));
    await blocks(14);
    first.unmount();
    render(overrides);
    await userEvent.click(await screen.findByTestId('kn-edit-draft-restore'));
    await blocks(14);
    etag = '"v2"';
    label = 'Renamed meanwhile';
    await userEvent.click(screen.getByTestId('document-editor-save'));
    await userEvent.click(await screen.findByTestId('kn-edit-conflict-mine'));
    await waitFor(() => expect(screen.queryByTestId('document-editor-dirty')).toBeNull());
    expect(saves.map(([sent]) => sent)).toEqual(['"v1"', '"v2"']);
    // Only the changed member goes, so the other person's name stays.
    expect(Object.keys(saves[1]?.[1] ?? {})).toEqual(['body']);
  });
});
