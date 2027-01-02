// `kn.document-template-new` (kn-dev spec p6/17 R36).
import { screen, waitFor } from '@testing-library/react';
import { describe, expect, it } from 'vitest';
import { type ApiHandler, apiError, jsonApi, list, SEED_ROUTES } from '../../../../../src/testing/shell.tsx';
import { renderBlock } from '../../testing.tsx';
import { INSPECTION } from '../form-templates/fixtures.ts';
import { deriveKey } from './model.ts';
import { NewTemplate } from './NewTemplate.tsx';

const PROPS = {
  editRoute: 'core.document-templates.edit',
  listRoute: 'core.document-templates',
  formEditRoute: 'core.form-templates.edit',
  formListRoute: 'core.form-templates',
};
const ID = '0190a000-0000-7000-8000-00000000d001';

const [seed] = SEED_ROUTES;
if (seed === undefined) throw new Error('no seeded route');
const ROWS = [
  ...SEED_ROUTES,
  { ...seed, id: 'dt-list', name: 'core.document-templates', path: '/document-templates' },
  { ...seed, id: 'dt-edit', name: 'core.document-templates.edit', path: '/document-templates/:id' },
  { ...seed, id: 'ft-list', name: 'core.form-templates', path: '/form-templates' },
  { ...seed, id: 'ft-edit', name: 'core.form-templates.edit', path: '/form-templates/:id' },
];

/** A collection's definition: a plain field, and one to a user, who can sign. */
const definition = (name: string, reference: object = {}) => ({
  type: 'collection-definitions',
  id: name,
  attributes: {
    name,
    displayName: name,
    kind: 'data',
    fields: [
      { name: 'title', displayName: 'Title', type: 'STRING', required: false, systemMaintained: false },
      { name: 'member', displayName: 'Member', type: 'STRING', required: false, systemMaintained: false, ...reference },
    ],
  },
});

function render(overrides: Record<string, ApiHandler> = {}, props: Record<string, string> = PROPS) {
  return renderBlock(NewTemplate, props, {
    rows: ROWS,
    api: {
      'GET /api/collections': () =>
        list(
          [{ type: 'collections', id: 'c1', attributes: { name: 'orders', displayName: 'Orders', active: true } }],
          '/api/collections',
        ),
      'POST /api/document-templates': (request) =>
        jsonApi(201, { data: { ...(request.body as { data: object }).data, id: ID } }),
      'GET /api/collection-definitions/orders': () =>
        jsonApi(200, { data: definition('orders', { type: 'LOOKUP', reference: { target: 'users' } }) }),
      'GET /api/collection-definitions/users': () => jsonApi(200, { data: definition('users') }),
      'POST /api/form-template-inspections': () =>
        jsonApi(201, {
          data: { type: 'form-template-inspections', id: 'fti_1', attributes: { ...INSPECTION, pages: [] } },
        }),
      'POST /api/form-templates': (request) =>
        jsonApi(201, { data: { ...(request.body as { data: object }).data, id: ID } }),
      ...overrides,
    },
  });
}

type User = ReturnType<typeof renderBlock>['user'];
const fill = async (user: User, name = 'Order letter') => {
  await screen.findByRole('option', { name: 'Orders' });
  await user.type(screen.getByLabelText(/^Name/), name);
  await user.selectOptions(screen.getByLabelText(/^Collection/), 'orders');
};
const create = () => screen.getByRole('button', { name: 'Create' });

describe('kn.document-template-new', () => {
  it('creates an inactive template holding its name and opens the editor', async () => {
    const { router, requests, user } = render();
    expect(create()).toBeDisabled();
    await fill(user);
    expect(screen.getByLabelText(/^Key/)).toHaveValue('order-letter');
    await user.click(create());
    await waitFor(() => expect(router.state.location.pathname).toBe(`/document-templates/${ID}`));
    expect(requests.find((request) => request.method === 'POST')?.body).toEqual({
      data: {
        type: 'document-templates',
        attributes: {
          key: 'order-letter',
          label: 'Order letter',
          collection: 'orders',
          active: false,
          body: [{ type: 'paragraph', content: [{ type: 'text', text: 'Order letter' }] }],
        },
      },
    });
  });

  it('keeps a typed key when the name changes', async () => {
    const { user } = render();
    await fill(user);
    const key = screen.getByLabelText(/^Key/);
    await user.clear(key);
    expect(create()).toBeDisabled();
    await user.type(key, 'letter');
    await user.type(screen.getByLabelText(/^Name/), ' two');
    expect(key).toHaveValue('letter');
  });

  it('shows a refusal at its field and keeps the form', async () => {
    const { router, user } = render({
      'POST /api/document-templates': () =>
        jsonApi(400, {
          errors: [
            {
              status: '400',
              code: 'unique',
              detail: 'Value must be unique',
              source: { pointer: '/data/attributes/key' },
            },
          ],
        }),
    });
    await fill(user);
    const before = router.state.location.pathname;
    await user.click(create());
    expect(await screen.findByText('Value must be unique')).toBeVisible();
    expect(screen.getByLabelText(/^Key/)).toBeInvalid();
    expect(screen.queryByTestId('error-message')).toBeNull();
    expect(router.state.location.pathname).toBe(before);
    await user.type(screen.getByLabelText(/^Key/), '-2');
    expect(screen.queryByText('Value must be unique')).toBeNull();
    expect(create()).toBeEnabled();
  });

  it('says a refusal that names no field above the buttons', async () => {
    const { user } = render({
      'POST /api/document-templates': () => apiError(403, 'FORBIDDEN', 'You may not customize this workspace'),
    });
    await fill(user);
    await user.click(create());
    expect(await screen.findByTestId('error-message')).toHaveTextContent('You may not customize this workspace');
  });

  it('offers Retry when the collections cannot be read', async () => {
    render({ 'GET /api/collections': () => apiError(403, 'FORBIDDEN') });
    expect(await screen.findByRole('button', { name: /try again|retry/i })).toBeVisible();
  });
});

describe('kn.document-template-new, a PDF form', () => {
  const PDF = new File(['a form'], 'form.pdf', { type: 'application/pdf' });
  const chooseForm = (user: User) => user.click(screen.getByRole('radio', { name: 'Use a PDF form' }));

  it('starts with a document and is chosen with the keyboard', async () => {
    const { user } = render();
    const document = screen.getByRole('radio', { name: 'Design a document' });
    expect(document).toBeChecked();
    expect(screen.queryByLabelText('PDF form')).toBeNull();
    document.focus();
    await user.keyboard('{ArrowDown}');
    expect(screen.getByRole('radio', { name: 'Design a form' })).toBeChecked();
    await user.keyboard('{ArrowDown}');
    expect(screen.getByRole('radio', { name: 'Use a PDF form' })).toBeChecked();
    expect(screen.getByLabelText('PDF form')).toBeVisible();
  });

  it('offers no choice without a form editor to open', async () => {
    render({}, { editRoute: PROPS.editRoute, listRoute: PROPS.listRoute });
    await screen.findByRole('option', { name: 'Orders' });
    expect(screen.queryByRole('radio')).toBeNull();
  });

  it('creates an inactive form over the PDF and opens its editor', async () => {
    const { router, requests, user } = render();
    await chooseForm(user);
    await fill(user);
    await waitFor(() => expect(screen.getByLabelText('Signer')).toHaveValue('member'));
    expect(create()).toBeDisabled();
    await user.upload(screen.getByLabelText('PDF form'), PDF);
    await user.click(create());
    await waitFor(() => expect(router.state.location.pathname).toBe(`/form-templates/${ID}`));
    expect(requests.some((request) => request.path === '/api/document-templates')).toBe(false);
    expect(requests.find((request) => request.path === '/api/form-templates')?.body).toMatchObject({
      data: {
        type: 'form-templates',
        attributes: {
          key: 'order-letter',
          label: 'Order letter',
          collection: 'orders',
          active: false,
          signer: 'member',
          source: btoa('a form'),
        },
      },
    });
  });

  it("shows the PDF's refusal at the PDF until another is chosen", async () => {
    const { user } = render({
      'POST /api/form-template-inspections': () =>
        jsonApi(400, {
          errors: [
            {
              status: '400',
              code: 'formSourceUnreadable',
              detail: 'This is not a PDF',
              source: { pointer: '/data/attributes/source' },
            },
          ],
        }),
    });
    await chooseForm(user);
    await fill(user);
    await waitFor(() => expect(screen.getByLabelText('Signer')).toHaveValue('member'));
    await user.upload(screen.getByLabelText('PDF form'), PDF);
    await user.click(create());
    expect(await screen.findByText('This is not a PDF')).toBeVisible();
    expect(screen.getByLabelText('PDF form')).toBeInvalid();
    expect(screen.queryByTestId('error-message')).toBeNull();
    await user.upload(screen.getByLabelText('PDF form'), new File(['another'], 'b.pdf', { type: 'application/pdf' }));
    expect(screen.queryByText('This is not a PDF')).toBeNull();
    expect(create()).toBeEnabled();
  });

  it('Cancel opens the list of the chosen kind', async () => {
    const { router, user } = render();
    await chooseForm(user);
    await user.click(screen.getByRole('button', { name: 'Cancel' }));
    await waitFor(() => expect(router.state.location.pathname).toBe('/form-templates'));
  });
});

describe('kn.document-template-new, a designed form', () => {
  it('asks for no PDF, creates a form with every box and opens its editor', async () => {
    const { router, requests, user } = render();
    await user.click(screen.getByRole('radio', { name: 'Design a form' }));
    await fill(user, 'Visit');
    await waitFor(() => expect(screen.getByLabelText('Signer')).toHaveValue('member'));
    expect(screen.queryByLabelText('PDF form')).toBeNull();
    await user.click(create());
    await waitFor(() => expect(router.state.location.pathname).toBe(`/form-templates/${ID}`));
    expect(requests.some((request) => request.path === '/api/form-template-inspections')).toBe(false);
    const text = (value: string) => ({ type: 'paragraph', content: [{ type: 'text', text: value }] });
    expect(requests.find((request) => request.path === '/api/form-templates')?.body).toEqual({
      data: {
        type: 'form-templates',
        attributes: {
          key: 'visit',
          label: 'Visit',
          collection: 'orders',
          signer: 'member',
          active: false,
          fields: [{ name: 'newField', label: 'New field', type: 'text' }],
          signature: { statement: 'I have read this form and my answers are true.' },
          layout: {
            body: [
              { type: 'heading', level: 1, content: [{ type: 'text', text: 'Visit' }] },
              text('New field'),
              { type: 'answer', field: 'newField', height: 7, border: 'box' },
              { type: 'paragraph', content: [{ type: 'statement' }] },
              text('Signature'),
              { type: 'signature', height: 15 },
              text('Date of signing'),
              { type: 'signedOn', height: 7, width: 50 },
            ],
          },
        },
      },
    });
  });
});

describe('deriveKey', () => {
  it.each([
    ['Order letter', 'order-letter'],
    ['  Résumé (v2)! ', 'resume-v2'],
    ['2026 — Statement', 'statement'],
    ['請求書', ''],
    [`a${' b'.repeat(60)}`, `a${'-b'.repeat(31)}`],
  ])('%s', (name, key) => {
    expect(deriveKey(name)).toBe(key);
  });
});
