// `kn.form-template-editor` (kn-dev spec p6/17 R9, R37–R39 → Test map).
import { fireEvent, screen, waitFor, within } from '@testing-library/react';
import { describe, expect, it } from 'vitest';
import {
  type ApiHandler,
  type ApiRequest,
  apiError,
  jsonApi,
  list,
  SEED_ROUTES,
} from '../../../../../src/testing/shell.tsx';
import { renderBlock } from '../../testing.tsx';
import { FormTemplateEditor } from './FormTemplateEditor.tsx';
import { box, INSPECTION, pdfField } from './fixtures.ts';
import type { Inspection } from './model.ts';

const ID = '0190a000-0000-7000-8000-00000000f001';
const COPY = '0190a000-0000-7000-8000-00000000f002';
const IMAGE = 'data:image/png;base64,iVBORw0KGgo=';
const NAME = 'form[0].page1[0].f1_01[0]';

const ITEM = {
  key: 'membership-2026',
  label: 'Membership form',
  collection: 'memberships',
  active: true,
  source: 'b2xk',
  signer: 'person.account',
  keepDays: 0,
  fields: [
    {
      name: 'fullName',
      label: 'Full name',
      type: 'text',
      pdfField: NAME,
      place: { page: 1, x: 50, y: 100, width: 100, height: 14 },
    },
  ],
  signature: { statement: 'I agree.', place: { page: 1, x: 50, y: 700, width: 200, height: 24 } },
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
const reference = (target: string) => ({ type: 'LOOKUP', isRelationship: true, reference: { target } });
const schema = (name: string, displayName: string, fields: unknown[]) => () =>
  jsonApi(200, {
    data: {
      type: 'collection-definitions',
      id: name,
      attributes: { name, displayName, systemCollection: false, readOnly: false, kind: 'data', fields },
    },
  });

const inspected = (request: ApiRequest, inspection: Inspection) => {
  const { pages } = (request.body as { data: { attributes: { pages: number[] } } }).data.attributes;
  return jsonApi(201, {
    data: {
      type: 'form-template-inspections',
      id: 'fti_1',
      attributes: { ...inspection, pages: pages.map((number) => ({ number, width: 800, height: 1067, image: IMAGE })) },
    },
  });
};

const [seed] = SEED_ROUTES;
if (seed === undefined) throw new Error('no seeded route');
const ROWS = [
  ...SEED_ROUTES,
  { ...seed, id: 'ft-list', name: 'core.form-templates', path: '/form-templates' },
  { ...seed, id: 'ft-edit', name: 'core.form-templates.edit', path: '/form-templates/:id' },
];

function render(overrides: Record<string, ApiHandler> = {}, item: object = ITEM) {
  return renderBlock(
    FormTemplateEditor,
    { template: ID, listRoute: 'core.form-templates', editRoute: 'core.form-templates.edit' },
    {
      rows: ROWS,
      api: {
        [`GET /api/form-templates/${ID}`]: () =>
          jsonApi(200, { data: { type: 'form-templates', id: ID, attributes: item } }, { ETag: '"v1"' }),
        [`PATCH /api/form-templates/${ID}`]: (request) =>
          jsonApi(
            200,
            {
              data: {
                type: 'form-templates',
                id: ID,
                attributes: { ...item, ...(request.body as { data: { attributes: object } }).data.attributes },
              },
            },
            { ETag: '"v2"' },
          ),
        'POST /api/form-template-inspections': (request) => inspected(request, INSPECTION),
        'GET /api/collection-definitions/memberships': schema('memberships', 'Memberships', [
          field('number'),
          field('person', reference('people')),
        ]),
        'GET /api/collection-definitions/people': schema('people', 'People', [
          field('name'),
          field('taxNumber', { encrypted: true }),
          field('account', reference('users')),
        ]),
        'GET /api/collections': () =>
          list(
            [{ type: 'collections', id: 'c1', attributes: { name: 'choices', displayName: 'Choices', active: true } }],
            '/api/collections',
          ),
        ...overrides,
      },
    },
  );
}

type Rendered = ReturnType<typeof render>;
const boxAt = (pointer: string): HTMLElement => {
  const found = document.querySelector<HTMLElement>(`[data-testid="form-editor-box"][data-pointer="${pointer}"]`);
  if (found === null) throw new Error(`no box at ${pointer}`);
  return found;
};
const ready = async () => {
  await screen.findByTestId('form-editor-page-image');
  await screen.findByTestId('form-editor-unmapped');
};
const save = async ({ user, requests }: Rendered): Promise<Record<string, unknown>> => {
  await user.click(screen.getByTestId('form-editor-save'));
  await waitFor(() => expect(requests.some((request) => request.method === 'PATCH')).toBe(true));
  const sent = requests.filter((request) => request.method === 'PATCH').at(-1) as ApiRequest;
  expect(sent.ifMatch).toBe('"v1"');
  return (sent.body as { data: { attributes: Record<string, unknown> } }).data.attributes;
};
const upload = async ({ user }: Rendered) =>
  user.upload(
    screen.getByTestId('form-editor-new-edition'),
    new File(['new edition'], 'form.pdf', { type: 'application/pdf' }),
  );

describe('kn.form-template-editor', () => {
  it('shows core’s page image, and the PDF’s fields that are not on the form first', async () => {
    const { requests } = render();
    await ready();
    expect(screen.getByTestId('form-editor-page-image')).toHaveAttribute('src', IMAGE);
    const sent = requests.find((request) => request.path === '/api/form-template-inspections');
    expect(sent?.body).toEqual({
      data: { type: 'form-template-inspections', attributes: { source: 'b2xk', pages: [1] } },
    });
    const list = screen.getByTestId('form-editor-fields');
    const parts = [...list.querySelectorAll('[data-testid]')].map((part) => part.getAttribute('data-testid'));
    expect(parts.indexOf('form-editor-unmapped')).toBeLessThan(parts.indexOf('form-editor-field'));
    // The name is mapped; the push button is never offered.
    expect(screen.queryByRole('button', { name: 'Add Full name' })).toBeNull();
    expect(screen.queryByRole('button', { name: 'Add print' })).toBeNull();
  });

  it('adds, moves and resizes a box with the keyboard', async () => {
    const view = render();
    const { user } = view;
    await ready();
    await user.click(screen.getByTestId('form-editor-add'));
    // The new box has the focus, so the arrows place it at once.
    const added = boxAt('/fields/1/place');
    expect(added).toHaveFocus();
    await user.keyboard('{ArrowRight}{ArrowRight}{ArrowDown}{Shift>}{ArrowRight}{ArrowUp}{/Shift}');
    expect(screen.getByTestId('form-editor-position')).toHaveTextContent(
      'New field: page 1, 42 from the left, 41 from the top, 121 × 13 points',
    );
    const fields = (await save(view)).fields as unknown[];
    expect(fields[1]).toEqual({
      name: 'newField',
      label: 'New field',
      type: 'text',
      place: { page: 1, x: 42, y: 41, width: 121, height: 13 },
    });
  });

  it('has one tab stop on the page: the chosen box', async () => {
    const { user } = render();
    await ready();
    const stops = () => screen.getAllByTestId('form-editor-box').filter((entry) => entry.tabIndex === 0);
    expect(stops()).toEqual([boxAt('/fields/0/place')]);
    await user.click(screen.getByRole('button', { name: /^Signature/, pressed: false, description: '' }));
    expect(stops()).toEqual([boxAt('/signature/place')]);
  });

  it('moves, resizes and draws a box with the pointer', async () => {
    const view = render();
    await ready();
    const page = screen.getByTestId('form-editor-page');
    // Half size: one pixel is two points.
    page.getBoundingClientRect = () => new DOMRect(0, 0, 300, 400);
    const drag = (target: HTMLElement, from: [number, number], to: [number, number]) => {
      fireEvent.pointerDown(target, { button: 0, clientX: from[0], clientY: from[1] });
      fireEvent.pointerMove(page, { clientX: to[0], clientY: to[1] });
      fireEvent.pointerUp(page);
    };
    drag(boxAt('/fields/0/place'), [30, 52], [40, 62]);
    drag(screen.getByTestId('form-editor-resize'), [80, 70], [90, 75]);
    drag(page, [100, 200], [150, 210]);
    // A press that does not move is no drag.
    drag(boxAt('/signature/place'), [30, 355], [31, 355]);
    const sent = await save(view);
    expect(Object.keys(sent)).toEqual(['fields']);
    expect((sent.fields as { place: object }[]).map((entry) => entry.place)).toEqual([
      { page: 1, x: 70, y: 120, width: 120, height: 24 },
      { page: 1, x: 200, y: 400, width: 100, height: 20 },
    ]);
  });

  it('makes one choice of radio boxes that share a PDF field', async () => {
    const view = render();
    await ready();
    await view.user.click(screen.getAllByRole('button', { name: 'Add Plan' })[0] as HTMLElement);
    expect(within(screen.getByTestId('form-editor-options')).getAllByRole('group')).toHaveLength(2);
    const fields = (await save(view)).fields as object[];
    expect(fields[1]).toMatchObject({
      type: 'choice',
      pdfField: 'plan',
      options: [
        { value: 'basic', place: { x: 50, y: 160 } },
        { value: 'full', place: { x: 120, y: 160 } },
      ],
    });
  });

  it('offers checkboxes as one choice, and the admin confirms or keeps them separate', async () => {
    const view = render();
    const { user } = view;
    await ready();
    const offer = screen.getByTestId('form-editor-choice-offer');
    expect(offer).toHaveTextContent('These 3 checkboxes look like one choice.Weekly, Monthly, Yearly');
    // Add all leaves the question open.
    await user.click(screen.getByTestId('form-editor-map-all'));
    expect(screen.getByTestId('form-editor-choice-offer')).toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: 'Make one choice' }));
    expect(screen.queryByTestId('form-editor-choice-offer')).toBeNull();
    const fields = (await save(view)).fields as { type: string; options?: { label: string }[] }[];
    const choices = fields.filter((entry) => entry.type === 'choice');
    expect(choices.at(-1)?.options?.map((option) => option.label)).toEqual(['Weekly', 'Monthly', 'Yearly']);
  });

  it('lists the checkboxes on their own once kept separate', async () => {
    const { user } = render();
    await ready();
    await user.click(screen.getByRole('button', { name: 'Keep separate' }));
    expect(screen.queryByTestId('form-editor-choice-offer')).toBeNull();
    const left = within(screen.getByTestId('form-editor-unmapped'));
    for (const name of ['Add Weekly', 'Add Monthly', 'Add Yearly']) {
      expect(left.getByRole('button', { name })).toBeInTheDocument();
    }
  });

  it('a new edition moves the boxes, marks them, and saves nothing until Save', async () => {
    const next: Inspection = {
      ...INSPECTION,
      fields: [
        pdfField(NAME, { label: 'Full name', boxes: [box(80, 140)] }),
        pdfField('county', { label: 'County', boxes: [box(50, 300)] }),
      ],
    };
    const old = {
      ...ITEM,
      fields: [
        ...ITEM.fields,
        {
          name: 'second',
          label: 'Second line',
          type: 'text',
          pdfField: 'form[0].page1[0].f1_02[0]',
          place: { page: 1, x: 50, y: 130, width: 100, height: 14 },
        },
      ],
    };
    const view = render(
      {
        'POST /api/form-template-inspections': (request) =>
          inspected(
            request,
            (request.body as { data: { attributes: { source: string } } }).data.attributes.source === 'b2xk'
              ? INSPECTION
              : next,
          ),
      },
      old,
    );
    const { user, requests } = view;
    await ready();
    await upload(view);
    expect(await screen.findByTestId('form-editor-to-check')).toHaveTextContent('2 boxes changed');
    // One undo takes back the edition with what it marked (p8/45 R2).
    await user.click(screen.getByTestId('kn-edit-undo'));
    expect(screen.queryByTestId('form-editor-to-check')).toBeNull();
    expect(screen.queryByTestId('form-editor-dirty')).toBeNull();
    await user.click(screen.getByTestId('kn-edit-redo'));
    expect(screen.getByTestId('form-editor-to-check')).toHaveTextContent('2 boxes changed');
    expect(boxAt('/fields/0/place')).toHaveAttribute('data-check', 'true');
    expect(boxAt('/signature/place')).toHaveAttribute('data-check', 'true');
    expect(screen.getByTestId('form-editor-gone')).toHaveTextContent('Second line');
    expect(screen.getByTestId('form-editor-unmapped-field')).toHaveTextContent('CountyNew in this PDF');
    expect(requests.some((request) => request.method === 'PATCH')).toBe(false);
    // The admin says one is right; moving the other settles it too.
    await user.click(boxAt('/fields/0/place'));
    await user.click(screen.getByTestId('form-editor-checked'));
    expect(screen.getByTestId('form-editor-to-check')).toHaveTextContent('1 box changed');
    boxAt('/signature/place').focus();
    await user.keyboard('{ArrowDown}');
    expect(screen.queryByTestId('form-editor-to-check')).toBeNull();
    const sent = await save(view);
    expect(Object.keys(sent).sort()).toEqual(['fields', 'signature', 'source']);
    expect(sent.source).toBe(btoa('new edition'));
    expect((sent.fields as { place: object }[]).map((entry) => entry.place)).toEqual([
      { page: 1, x: 80, y: 140, width: 100, height: 14 },
    ]);
  });

  it('keeps the draft and says why when the new PDF is refused', async () => {
    const view = render({
      'POST /api/form-template-inspections': (request) =>
        (request.body as { data: { attributes: { source: string } } }).data.attributes.source === 'b2xk'
          ? inspected(request, INSPECTION)
          : apiError(400, 'formSourceUnreadable', 'The file needs a password'),
    });
    await ready();
    await upload(view);
    expect(await screen.findByText('The file needs a password')).toBeVisible();
    expect(screen.queryByTestId('form-editor-dirty')).toBeNull();
  });

  it('copies the saved form under a new key and opens the copy', async () => {
    const { user, router, requests } = render({
      'POST /api/form-templates': (request) =>
        jsonApi(201, { data: { ...(request.body as { data: object }).data, id: COPY } }),
    });
    await ready();
    await user.click(screen.getByTestId('form-editor-copy'));
    const name = screen.getByTestId('form-copy-name');
    await user.clear(name);
    await user.type(name, 'Membership form 2027');
    expect(screen.getByTestId('form-copy-key')).toHaveValue('membership-form-2027');
    fireEvent.change(screen.getByTestId('form-copy-from'), { target: { value: '2026-12-15' } });
    await user.click(screen.getByTestId('form-copy-create'));
    await waitFor(() => expect(router.state.location.pathname).toBe(`/form-templates/${COPY}`));
    expect(requests.find((request) => request.path === '/api/form-templates')?.body).toEqual({
      data: {
        type: 'form-templates',
        attributes: {
          ...ITEM,
          key: 'membership-form-2027',
          label: 'Membership form 2027',
          active: false,
          availableFrom: '2026-12-15',
        },
      },
    });
  });

  it('names the fields that decide who signs', async () => {
    const { user } = render();
    await ready();
    await user.click(screen.getByRole('tab', { name: 'Settings' }));
    await waitFor(() =>
      expect(screen.getByTestId('form-editor-signer-fields')).toHaveTextContent(
        'Whoever may write these fields chooses who signs: Person (Memberships), Account (People). Restrict who may write them.',
      ),
    );
  });

  it('says how a protected value is shown, and warns when nothing guards it', async () => {
    const { user } = render();
    await ready();
    await user.click(boxAt('/fields/0/place'));
    const prefill = screen.getByTestId('form-editor-prefill');
    await waitFor(() =>
      expect(within(prefill).getByRole('option', { name: 'Person › TaxNumber' })).toBeInTheDocument(),
    );
    await user.selectOptions(prefill, 'person.taxNumber');
    expect(screen.getByLabelText('Last characters shown')).toBeInTheDocument();
    expect(screen.queryByTestId('form-editor-unguarded')).toBeNull();
    await user.selectOptions(prefill, '');
    await user.click(screen.getByLabelText('Sensitive: show it only as a hint'));
    expect(screen.getByTestId('form-editor-unguarded')).toBeInTheDocument();
  });

  it('edits the statement, the run-as user and the records of an active form', async () => {
    const view = render({
      'GET /api/users': () => list([], '/api/users'),
      'GET /api/collection-definitions/choices': schema('choices', 'Choices', [
        field('title'),
        field('signed_at', { type: 'DATETIME' }),
        field('created', { systemMaintained: true }),
      ]),
    });
    const { user } = view;
    await ready();
    await user.click(boxAt('/signature/place'));
    await user.type(screen.getByTestId('form-editor-statement'), ' Truly.');
    await user.click(screen.getByRole('tab', { name: 'Records' }));
    await user.type(screen.getByLabelText('Run as'), 'automation@example.com');
    await user.click(screen.getByTestId('form-editor-add-write'));
    await screen.findByRole('option', { name: 'Choices' });
    await user.selectOptions(screen.getByLabelText('Create a record in'), 'choices');
    const target = await screen.findByTestId('form-editor-add-target');
    await screen.findByRole('option', { name: 'Title' });
    expect(within(target).queryByRole('option', { name: 'Created' })).toBeNull();
    await user.selectOptions(target, 'title');
    await user.selectOptions(screen.getByLabelText('Field'), 'fullName');
    await user.selectOptions(target, 'signed_at');
    await user.selectOptions(screen.getAllByLabelText('Gets')[1] as HTMLElement, 'signedAt');
    expect(await save(view)).toEqual({
      signature: { ...ITEM.signature, statement: 'I agree. Truly.' },
      runAs: 'automation@example.com',
      writes: [{ collection: 'choices', set: { title: { answer: 'fullName' }, signed_at: { signedAt: true } } }],
    });
  });

  it('links a new record to the form’s own, and offers no encrypted field of it', async () => {
    const view = render({
      'GET /api/collection-definitions/choices': schema('choices', 'Choices', [
        field('member', reference('memberships')),
      ]),
    });
    const { user } = view;
    await ready();
    await user.click(screen.getByRole('tab', { name: 'Records' }));
    await user.type(screen.getByLabelText('Run as'), 'automation@example.com');
    await user.click(screen.getByTestId('form-editor-add-write'));
    await screen.findByRole('option', { name: 'Choices' });
    await user.selectOptions(screen.getByLabelText('Create a record in'), 'choices');
    await screen.findByRole('option', { name: 'Member' });
    await user.selectOptions(screen.getByTestId('form-editor-add-target'), 'member');
    await user.selectOptions(screen.getByLabelText('Gets'), 'path');
    const source = screen.getByLabelText('Field');
    expect(within(source).getByRole('option', { name: 'The record itself' })).toBeTruthy();
    const offered = within(source)
      .getAllByRole('option')
      .map((option) => (option as HTMLOptionElement).value);
    expect(offered).toContain('person.name');
    expect(offered).not.toContain('person.taxNumber');
    await user.selectOptions(source, 'id');
    expect(await save(view)).toEqual({
      runAs: 'automation@example.com',
      writes: [{ collection: 'choices', set: { member: { path: 'id' } } }],
    });
  });

  it('lists the shown page’s fields that are not on the form, and all pages when asked', async () => {
    const view = render();
    const { user } = view;
    await ready();
    const left = within(screen.getByTestId('form-editor-unmapped'));
    expect(left.getByRole('heading')).toHaveTextContent('Page 1: not on the form yet (5)');
    expect(left.queryByRole('button', { name: 'Add notes' })).toBeNull();
    expect(screen.getByTestId('form-editor-choice-offer')).toBeInTheDocument();
    const all = screen.getByTestId('form-editor-all-pages');
    expect(all).toHaveTextContent('Show all pages (6)');
    await user.click(all);
    expect(all).toHaveAttribute('aria-pressed', 'true');
    expect(left.getByRole('button', { name: 'Add notes' })).toHaveTextContent('Page 2');
    await user.click(all);
    await user.click(screen.getByRole('button', { name: 'Next page' }));
    expect(left.getByRole('heading')).toHaveTextContent('Page 2: not on the form yet (1)');
    expect(screen.queryByTestId('form-editor-choice-offer')).toBeNull();
    // Adds this page's only.
    expect(screen.getByTestId('form-editor-map-all')).toHaveTextContent("Add this page's");
    await user.click(screen.getByTestId('form-editor-map-all'));
    expect(left.getByText('Every field of this page is on the form.')).toBeInTheDocument();
    const fields = (await save(view)).fields as { name: string }[];
    expect(fields.map((entry) => entry.name)).toEqual(['fullName', 'notes']);
  });

  it('lists system fields last in the prefill picker, still to be chosen', async () => {
    const view = render({
      'GET /api/collection-definitions/memberships': schema('memberships', 'Memberships', [
        field('createdBy', { ...reference('people'), systemMaintained: true }),
        field('number'),
        field('person', reference('people')),
      ]),
      'GET /api/collection-definitions/people': schema('people', 'People', [
        field('updatedAt', { type: 'DATETIME', systemMaintained: true }),
        field('name'),
        field('account', reference('users')),
      ]),
    });
    const { user } = view;
    await ready();
    await user.click(boxAt('/fields/0/place'));
    const prefill = screen.getByTestId('form-editor-prefill');
    const group = await within(prefill).findByRole('group', { name: 'System fields' });
    const values = (within_: HTMLElement) =>
      within(within_)
        .getAllByRole('option')
        .map((option) => (option as HTMLOptionElement).value);
    await waitFor(() =>
      expect(values(group)).toEqual(['createdBy', 'createdBy.updatedAt', 'createdBy.name', 'person.updatedAt']),
    );
    expect(values(prefill).slice(0, 4)).toEqual(['', 'number', 'person', 'person.name']);
    expect(prefill.lastElementChild).toBe(group);
    await user.selectOptions(prefill, 'createdBy.name');
    expect(((await save(view)).fields as object[])[0]).toMatchObject({ prefill: 'createdBy.name' });
  });

  it('starts a money field with two decimals at the end of its box, still to be changed', async () => {
    const view = render();
    const { user } = view;
    await ready();
    await user.click(boxAt('/fields/0/place'));
    await user.selectOptions(screen.getByTestId('form-editor-type'), 'money');
    expect(screen.getByTestId('document-editor-format-minDigits')).toHaveValue('2');
    expect(screen.getByLabelText('Alignment')).toHaveValue('end');
    await user.selectOptions(screen.getByLabelText('Alignment'), 'center');
    expect(((await save(view)).fields as object[])[0]).toMatchObject({
      type: 'money',
      format: { kind: 'number', digits: 6, minDigits: 2 },
      align: 'center',
    });
  });

  it('puts the date of signing beside the signature, on no other box', async () => {
    const taken = { page: 1, x: 255, y: 695, width: 200, height: 30 };
    const view = render({}, { ...ITEM, fields: [{ ...ITEM.fields[0], place: taken }] });
    await ready();
    await view.user.click(screen.getByTestId('form-editor-add-date'));
    const { datePlace } = (await save(view)).signature as { datePlace: typeof taken };
    expect(datePlace).toMatchObject({ page: 1, width: 100, height: 24 });
    expect(datePlace.y + datePlace.height <= 695 || datePlace.y >= 725 || datePlace.x >= 455).toBe(true);
  });

  it('names the record and the field of an unfinished write, and what is missing', async () => {
    const view = render({
      'GET /api/collection-definitions/choices': schema('choices', 'Choices', [field('title'), field('note')]),
      [`PATCH /api/form-templates/${ID}`]: () =>
        jsonApi(400, {
          errors: ['title', 'note'].map((name) => ({
            status: '400',
            code: 'oneOf',
            detail: 'fails oneOf',
            source: { pointer: `/data/attributes/writes/0/set/${name}` },
          })),
        }),
    });
    const { user } = view;
    await ready();
    await user.click(screen.getByRole('tab', { name: 'Records' }));
    await user.click(screen.getByTestId('form-editor-add-write'));
    await screen.findByRole('option', { name: 'Choices' });
    await user.selectOptions(screen.getByLabelText('Create a record in'), 'choices');
    await screen.findByRole('option', { name: 'Title' });
    await user.selectOptions(screen.getByTestId('form-editor-add-target'), 'title');
    await user.selectOptions(screen.getByTestId('form-editor-add-target'), 'note');
    await user.selectOptions(screen.getAllByLabelText('Gets')[1] as HTMLElement, 'path');
    await user.click(screen.getByTestId('form-editor-save'));
    const answer = 'Record 1 (Choices), field “Title”: choose the answer it gets.';
    const path = 'Record 1 (Choices), field “Note”: choose the field of the record it gets.';
    expect(await screen.findByText(answer)).toBeInTheDocument();
    expect(screen.getByText(path)).toBeInTheDocument();
    expect(screen.queryByText('fails oneOf')).toBeNull();
    // Another tab says it too.
    await user.click(screen.getByRole('tab', { name: 'Fields' }));
    expect(screen.getByText(answer)).toBeInTheDocument();
  });

  it('shows the time zone of the signing date while the template sets none', async () => {
    const { user, requests } = render({
      'GET /api/admin/settings': () =>
        list(
          [{ type: 'settings', id: 's1', attributes: { key: 'users.timezone.default', value: 'Europe/Berlin' } }],
          '/api/admin/settings',
        ),
    });
    await ready();
    await user.click(screen.getByRole('tab', { name: 'Settings' }));
    expect(await screen.findByTestId('form-editor-signing-zone')).toHaveTextContent('time zone: Europe/Berlin.');
    expect(requests.some((request) => request.path === '/api/admin/settings')).toBe(true);
    await user.selectOptions(screen.getByLabelText('Time zone'), 'fixed');
    expect(screen.queryByTestId('form-editor-signing-zone')).toBeNull();
    await user.selectOptions(screen.getByLabelText('Time zone'), 'tenant');
    expect(screen.getByTestId('form-editor-signing-zone')).toBeInTheDocument();
  });

  it('says the workspace’s time zone is used when the admin may not read which', async () => {
    const { user } = render({ 'GET /api/admin/settings': () => apiError(403, 'FORBIDDEN', 'No') });
    await ready();
    await user.click(screen.getByRole('tab', { name: 'Settings' }));
    expect(await screen.findByTestId('form-editor-signing-zone')).toHaveTextContent('may differ from yours');
  });

  it('names a box’s measures in points and an active form as startable', async () => {
    const { user } = render();
    await ready();
    await user.click(boxAt('/fields/0/place'));
    expect(screen.getByLabelText('Height')).toBeTruthy();
    expect(screen.queryByLabelText('Height (mm)')).toBeNull();
    await user.click(screen.getByRole('tab', { name: 'Settings' }));
    expect(screen.getByLabelText('Active: can be started')).toBeTruthy();
  });

  it('adds a rule over the form’s fields', async () => {
    const view = render();
    const { user } = view;
    await ready();
    await user.click(screen.getByRole('tab', { name: 'Rules' }));
    await user.click(screen.getByTestId('form-editor-add-rule'));
    await user.type(screen.getByLabelText('Message'), 'Not allowed.');
    expect(await save(view)).toEqual({
      rules: [
        { name: 'rule-1', field: 'fullName', message: 'Not allowed.', when: { path: 'fullName', op: 'isNotNull' } },
      ],
    });
  });

  it('renames a field when the name is finished, and refuses one that is taken', async () => {
    const { user } = render({}, { ...ITEM, fields: [...ITEM.fields, { ...ITEM.fields[0], name: 'other' }] });
    await ready();
    await user.click(boxAt('/fields/0/place'));
    const name = screen.getByTestId('form-editor-name');
    await user.clear(name);
    await user.type(name, 'other');
    expect(screen.getByRole('alert')).toHaveTextContent('Another field has this name.');
    await user.tab();
    expect(screen.queryByTestId('form-editor-dirty')).toBeNull();
    await user.type(name, 'Name');
    await user.tab();
    expect(screen.getByTestId('form-editor-name')).toHaveValue('otherName');
    expect(screen.getByTestId('form-editor-dirty')).toBeInTheDocument();
  });

  it('shows a refused save at its field', async () => {
    const { user } = render({
      [`PATCH /api/form-templates/${ID}`]: () =>
        jsonApi(400, {
          errors: [
            {
              status: '400',
              code: 'formPlaceInvalid',
              detail: 'The box leaves the page.',
              source: { pointer: '/data/attributes/fields/0/place' },
            },
          ],
        }),
    });
    await ready();
    await user.click(boxAt('/fields/0/place'));
    await user.keyboard('{ArrowRight}');
    await user.click(screen.getByTestId('form-editor-save'));
    await waitFor(() => expect(boxAt('/fields/0/place')).toHaveAttribute('data-problem', 'true'));
    expect(screen.getByTestId('form-editor-inspector')).toHaveTextContent('The box leaves the page.');
  });

  it('previews the draft for a sample record when asked', async () => {
    const { user, requests } = render({
      'GET /api/_search': () =>
        jsonApi(200, { data: [{ type: 'memberships', id: 'm1', meta: { label: 'Member 1' } }] }),
      'POST /api/form-template-previews': () =>
        jsonApi(201, {
          data: {
            type: 'form-template-previews',
            id: 'ftp_1',
            attributes: {
              pageCount: 2,
              pages: [{ number: 1, width: 800, height: 1067, image: IMAGE }],
              overflow: ['fullName'],
            },
          },
        }),
    });
    await ready();
    expect(screen.getByTestId('form-editor-preview-run')).toBeDisabled();
    await user.type(screen.getByTestId('form-editor-sample-search'), 'Member');
    await screen.findByRole('option', { name: 'Member 1' });
    await user.selectOptions(screen.getByTestId('form-editor-sample'), 'm1');
    await user.click(screen.getByTestId('form-editor-preview-run'));
    expect(await screen.findByTestId('form-editor-preview-page')).toHaveAttribute('src', IMAGE);
    expect(screen.getByTestId('form-editor-overflow')).toHaveTextContent('Full name');
    expect(requests.find((request) => request.path === '/api/form-template-previews')?.body).toEqual({
      data: { type: 'form-template-previews', attributes: { definition: ITEM, record: 'm1', pages: [1] } },
    });
  });
});
