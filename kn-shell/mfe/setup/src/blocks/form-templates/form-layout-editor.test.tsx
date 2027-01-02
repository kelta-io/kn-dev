// `kn.form-template-editor` over a form designed as a layout (kn-dev spec p6/18 R24-R26).
import { screen, waitFor, within } from '@testing-library/react';
import { describe, expect, it } from 'vitest';
import { type ApiHandler, type ApiRequest, jsonApi, list, SEED_ROUTES } from '../../../../../src/testing/shell.tsx';
import { renderBlock } from '../../testing.tsx';
import { FormTemplateEditor } from './FormTemplateEditor.tsx';

const ID = '0190a000-0000-7000-8000-00000000f001';
const IMAGE = 'data:image/png;base64,iVBORw0KGgo=';

const LAYOUT = {
  body: [
    { type: 'heading', level: 1, content: [{ type: 'text', text: 'Visit' }] },
    { type: 'answer', field: 'name', height: 7, border: 'box' },
    { type: 'paragraph', content: [{ type: 'statement' }] },
    { type: 'signature', height: 15 },
  ],
};
const ITEM = {
  key: 'visit',
  label: 'Visit',
  collection: 'visits',
  active: false,
  signer: 'user',
  fields: [
    { name: 'name', label: 'Full name', type: 'text' },
    {
      name: 'size',
      label: 'Size',
      type: 'choice',
      options: [
        { value: 's', label: 'Small' },
        { value: 'l', label: 'Large' },
      ],
    },
  ],
  signature: { statement: 'I agree.' },
  layout: LAYOUT,
};

const [seed] = SEED_ROUTES;
if (seed === undefined) throw new Error('no seeded route');
const ROWS = [
  ...SEED_ROUTES,
  { ...seed, id: 'ft-list', name: 'core.form-templates', path: '/form-templates' },
  { ...seed, id: 'ft-edit', name: 'core.form-templates.edit', path: '/form-templates/:id' },
];
type Attributes = Record<string, unknown>;
const attributesOf = (request: ApiRequest) => (request.body as { data: { attributes: Attributes } }).data.attributes;

function render(overrides: Record<string, ApiHandler> = {}) {
  return renderBlock(
    FormTemplateEditor,
    { template: ID, listRoute: 'core.form-templates', editRoute: 'core.form-templates.edit' },
    {
      rows: ROWS,
      api: {
        [`GET /api/form-templates/${ID}`]: () =>
          jsonApi(200, { data: { type: 'form-templates', id: ID, attributes: ITEM } }, { ETag: '"v1"' }),
        [`PATCH /api/form-templates/${ID}`]: (request) =>
          jsonApi(
            200,
            { data: { type: 'form-templates', id: ID, attributes: { ...ITEM, ...attributesOf(request) } } },
            { ETag: '"v2"' },
          ),
        'POST /api/form-template-previews': (request) =>
          jsonApi(201, {
            data: {
              type: 'form-template-previews',
              id: 'ftp_1',
              attributes: {
                pageCount: 1,
                pages: [{ number: 1, width: 800, height: 1067, image: IMAGE }],
                overflow: [],
                ...('template' in attributesOf(request) ? { drawingCurrent: false } : {}),
              },
            },
          }),
        'GET /api/collection-definitions/visits': () =>
          jsonApi(200, {
            data: {
              type: 'collection-definitions',
              id: 'visits',
              attributes: {
                name: 'visits',
                displayName: 'Visits',
                kind: 'data',
                fields: [{ name: 'title', displayName: 'Title', type: 'STRING', required: false }],
              },
            },
          }),
        'GET /api/_search': () => jsonApi(200, { data: [{ type: 'visits', id: 'v1', meta: { label: 'One' } }] }),
        'GET /api/collections': () => list([], '/api/collections'),
        ...overrides,
      },
    },
  );
}

type Rendered = ReturnType<typeof render>;
const save = async ({ user, requests }: Rendered): Promise<Attributes> => {
  await user.click(screen.getByTestId('form-editor-save'));
  await waitFor(() => expect(requests.some((request) => request.method === 'PATCH')).toBe(true));
  return attributesOf(requests.filter((request) => request.method === 'PATCH').at(-1) as ApiRequest);
};
const bodyOf = (attributes: Attributes) => (attributes.layout as typeof LAYOUT).body;
const MARKS = {
  type: 'paragraph',
  content: [
    { type: 'answerMark', field: 'size', option: 's' },
    { type: 'text', text: ' Small\u00a0\u00a0\u00a0' },
    { type: 'answerMark', field: 'size', option: 'l' },
    { type: 'text', text: ' Large' },
  ],
};

describe('kn.form-template-editor, a layout', () => {
  it('lists the fields with no box first, and offers no PDF', async () => {
    const { requests } = render();
    const open = await screen.findByTestId('form-editor-not-placed');
    expect(
      within(open)
        .getAllByTestId('form-editor-field')
        .map((row) => row.dataset.field),
    ).toEqual(['size']);
    const rows = screen.getAllByTestId('form-editor-field').map((row) => [row.dataset.field, row.dataset.placed]);
    expect(rows).toEqual([
      ['size', 'false'],
      ['name', 'true'],
    ]);
    expect(screen.queryByTestId('form-editor-new-edition')).toBeNull();
    expect(screen.queryByTestId('form-editor-page-image')).toBeNull();
    expect(requests.some((request) => request.path === '/api/form-template-inspections')).toBe(false);
  });

  it('places a choice with the keyboard alone, one square per option', async () => {
    const view = render();
    const { user } = view;
    const place = await screen.findByRole('button', { name: 'Place Size' });
    place.focus();
    await user.keyboard('{Enter}');
    expect(screen.queryByTestId('form-editor-not-placed')).toBeNull();
    const sent = await save(view);
    expect(bodyOf(sent)).toEqual([...LAYOUT.body, MARKS]);
    expect(sent).not.toHaveProperty('source');
  });

  it('adds a field and its box in one step', async () => {
    const view = render();
    const { user } = view;
    await screen.findByTestId('form-editor-not-placed');
    await user.click(screen.getByTestId('form-editor-add'));
    const sent = await save(view);
    expect((sent.fields as unknown[]).at(-1)).toEqual({ name: 'newField', label: 'New field', type: 'text' });
    expect(bodyOf(sent).at(-1)).toEqual({ type: 'answer', field: 'newField', height: 7, border: 'box' });
  });

  it('edits the statement at the block that shows it', async () => {
    const view = render();
    const { user } = view;
    await screen.findByTestId('form-editor-not-placed');
    const canvas = within(screen.getByTestId('document-editor-canvas'));
    await user.click(canvas.getByRole('button', { name: /^Signature/ }));
    const statement = screen.getByTestId('form-editor-statement');
    await user.clear(statement);
    await user.type(statement, 'It is true.');
    expect((await save(view)).signature).toEqual({ statement: 'It is true.' });
  });

  it('previews the draft by itself, and draws the saved form again when asked', async () => {
    const view = render();
    const { user, requests } = view;
    await screen.findByTestId('form-editor-not-placed');
    await user.type(screen.getByTestId('form-editor-sample-search'), 'One');
    await user.selectOptions(
      screen.getByTestId('form-editor-sample'),
      await screen.findByRole('option', { name: 'One' }),
    );
    const old = await screen.findByTestId('form-editor-drawing-old', {}, { timeout: 3000 });
    const previews = () => requests.filter((request) => request.path === '/api/form-template-previews');
    expect(attributesOf(previews()[0] as ApiRequest)).toMatchObject({ template: 'visit', pages: [1] });
    await user.click(within(old).getByTestId('form-editor-redraw'));
    await waitFor(() => expect(previews()).toHaveLength(2), { timeout: 3000 });
    const { definition } = attributesOf(previews()[1] as ApiRequest) as { definition: Attributes };
    expect(definition.layout).toEqual({ ...LAYOUT, redraw: 1 });
    expect((await save(view)).layout).toEqual({ ...LAYOUT, redraw: 1 });
  });
});
