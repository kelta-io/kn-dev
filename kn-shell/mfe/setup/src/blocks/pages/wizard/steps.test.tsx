import { ApiError } from '@kn/sdk';
import type { FieldTypeEntry } from '@kn/sdk/react';
import { screen, waitFor, within } from '@testing-library/react';
import type { UserEvent } from '@testing-library/user-event';
import type { ReactNode } from 'react';
import { describe, expect, it } from 'vitest';
import { apiError, jsonApi, list } from '../../../../../../src/testing/shell.tsx';
import type { FieldDraft } from '../../../core/fields.ts';
import { deriveFieldName, deriveName } from '../../../core/names.ts';
import { renderScreen } from '../../../testing.tsx';
import { FieldListEditor } from '../collections/FieldListEditor.tsx';
import { GrantMatrix } from '../profiles/GrantMatrix.tsx';
import { CollectionBasics } from './CollectionBasics.tsx';
import { CollectionReview } from './CollectionReview.tsx';
import { draftOf, EMPTY_DRAFT } from './context.tsx';
import { checkBasics, defineBody, defineErrors, displayFieldOf, EMPTY_BASICS, suggestPrefix } from './steps.ts';
import { Wizard, WizardStep } from './Wizard.tsx';

const NODE = { slotIds: {}, dispatch: () => undefined, on: {}, pending: false, slots: {} };
const node = (id: string) => ({ ...NODE, testId: `view-node-${id}`, nodeId: id });

/** The seeded `core.collections.new` view: the wizard and its four steps, as the runtime renders it. */
function SeededWizard(): ReactNode {
  const step = (id: string, title: string, child: ReactNode, requiresCreate?: string) => (
    <WizardStep
      key={id}
      {...node(id)}
      props={{ title, ...(requiresCreate === undefined ? {} : { requiresCreate }) }}
      slots={{ children: child }}
    />
  );
  return (
    <Wizard
      {...node('wizard')}
      props={{
        submit: 'core.collections.create',
        cancelRoute: 'core.collections',
        doneRoute: 'core.collections.detail',
        relatedRoute: 'core.profiles.detail',
      }}
      slots={{
        steps: [
          step('basics', 'Basics', <CollectionBasics {...node('basics-form')} props={{}} />),
          step('fields', 'Fields', <FieldListEditor {...node('fields-list')} props={{ mode: 'draft' }} />),
          step(
            'authorization',
            'Authorization',
            <GrantMatrix {...node('grants')} props={{ mode: 'draft' }} />,
            'profile-object-permissions',
          ),
          step('review', 'Review', <CollectionReview {...node('review-step')} props={{}} />),
        ],
      }}
    />
  );
}
const renderShell = (path: string, options: Parameters<typeof renderScreen>[2] = {}) =>
  renderScreen(path, () => <SeededWizard />, options);

const TYPES = [
  { key: 'STRING', displayName: 'String', renderer: 'text' },
  { key: 'TEXT', displayName: 'Text', renderer: 'textarea' },
  { key: 'DOUBLE', displayName: 'Number', renderer: 'number' },
  { key: 'LOOKUP', displayName: 'Lookup', renderer: 'reference' },
  { key: 'OLD', displayName: 'Old', renderer: 'text', active: false },
];
const TYPE_MAP: ReadonlyMap<string, FieldTypeEntry> = new Map(
  TYPES.map((t) => [
    t.key,
    {
      key: t.key,
      displayName: t.displayName,
      renderer: t.renderer,
      formatter: null,
      companions: [],
      active: t.active !== false,
    },
  ]),
);
const FIELD_TYPES = () =>
  list(TYPES.map((t) => ({ type: 'field-types', id: t.key, attributes: { ...t, active: t.active !== false } })));

const field = (name: string, type: string, required = false): FieldDraft => ({
  name,
  displayName: name,
  type,
  required,
  referenceTarget: '',
});

describe('wizard/steps', () => {
  it('derives the API name from the display name until it is edited', () => {
    expect(deriveName('My Test Collection')).toBe('my_test_collection');
    expect(deriveName('  2 Orders & Returns ')).toBe('orders__returns');
    expect(deriveName('Ünïcode')).toBe('ncode');
    expect(deriveName('x'.repeat(80))).toHaveLength(63);
    // A field's name holds no `-`.
    expect(deriveFieldName('Follow-up date')).toBe('follow_up_date');
  });

  it('checks the basics on the client', () => {
    expect(checkBasics(EMPTY_BASICS)).toEqual({
      displayName: 'core.wizard.error.required',
      name: 'core.wizard.error.required',
      idPrefix: 'core.wizard.error.required',
    });
    expect(checkBasics({ ...EMPTY_BASICS, displayName: 'A', name: 'Bad Name', idPrefix: 'abc' })).toEqual({
      name: 'core.wizard.error.namePattern',
    });
    expect(checkBasics({ ...EMPTY_BASICS, displayName: 'A', name: 'a-b_c1', idPrefix: 'abc' })).toEqual({});
    expect(checkBasics({ ...EMPTY_BASICS, displayName: 'A', name: 'abc', idPrefix: 'A12' })).toEqual({
      idPrefix: 'core.wizard.error.prefixPattern',
    });
    expect(checkBasics({ ...EMPTY_BASICS, displayName: 'A', name: 'abc', idPrefix: 'pat' })).toEqual({
      idPrefix: 'core.wizard.error.prefixTaken',
    });
  });

  it('suggests available prefixes from names and the registered resource prefix namespace', () => {
    expect(suggestPrefix('orders')).toBe('ord');
    expect(suggestPrefix('a-2')).toBe('aaa');
    expect(suggestPrefix('foo_bar', new Set(['foo', 'foa']))).toBe('fob');
    expect(suggestPrefix('patient')).toBe('paa'); // pat is reserved by personal-access-tokens.
    expect(suggestPrefix('')).toBe('');
  });

  it('hydrates a draft from before prefixes and keeps an explicitly chosen prefix', () => {
    const { idPrefix: _prefix, prefixEdited: _edited, ...oldBasics } = EMPTY_BASICS;
    const old = { ...EMPTY_DRAFT, basics: { ...oldBasics, displayName: 'Orders', name: 'orders' } };
    expect(draftOf(old).basics).toMatchObject({ name: 'orders', idPrefix: 'ord', prefixEdited: false });
    expect(draftOf({ ...old, basics: { ...old.basics, idPrefix: 'xyz', prefixEdited: true } }).basics).toMatchObject({
      idPrefix: 'xyz',
      prefixEdited: true,
    });
  });

  it('the display field defaults to the first required text field, else the first text field, else none', () => {
    const fields = [field('amount', 'DOUBLE'), field('label', 'STRING'), field('title', 'TEXT', true)];
    expect(displayFieldOf(null, fields, TYPE_MAP)).toBe('title');
    expect(displayFieldOf(null, fields.slice(0, 2), TYPE_MAP)).toBe('label');
    expect(displayFieldOf('label', fields, TYPE_MAP)).toBe('label');
    // A choice that is no longer a text field falls back to the default.
    expect(displayFieldOf('amount', fields, TYPE_MAP)).toBe('title');
    expect(displayFieldOf(null, [field('amount', 'DOUBLE')], TYPE_MAP)).toBe('');
  });

  it('builds one collection-definitions body with the display field and reference targets', () => {
    const basics = { ...EMPTY_BASICS, displayName: ' Orders ', name: 'orders', idPrefix: 'ord', description: '' };
    const owner = { ...field('owner', 'LOOKUP'), referenceTarget: 'users' };
    expect(defineBody(basics, [field('title', 'STRING', true), owner], 'title', TYPE_MAP)).toEqual({
      data: {
        type: 'collection-definitions',
        attributes: {
          name: 'orders',
          idPrefix: 'ord',
          displayName: 'Orders',
          active: true,
          composer: ['note', 'task'],
          inNewMenu: true,
          displayField: 'title',
          fields: [
            { name: 'title', displayName: 'title', type: 'STRING', required: true },
            {
              name: 'owner',
              displayName: 'owner',
              type: 'LOOKUP',
              required: false,
              reference: { collection: 'users' },
            },
          ],
        },
      },
    });
    const none = defineBody(basics, [], '', TYPE_MAP) as { data: { attributes: Record<string, unknown> } };
    expect(none.data.attributes).not.toHaveProperty('displayField');
  });

  it('sends each error of a refused definition to its input or field row', () => {
    const error = new ApiError({
      kind: 'http',
      status: 400,
      errors: [
        { detail: 'Name is taken', source: { pointer: '/data/attributes/name' } },
        { detail: 'Prefix is taken', source: { pointer: '/data/attributes/idPrefix' } },
        { detail: 'Field name is reserved', source: { pointer: '/data/attributes/fields/0/name' } },
        { detail: 'Unknown target', source: { pointer: '/data/attributes/fields/1/reference/collection' } },
        { detail: 'Display field must be text', source: { pointer: '/data/attributes/displayField' } },
      ],
    });
    expect(defineErrors(error, 'Failed')).toEqual({
      basics: { name: 'Name is taken', idPrefix: 'Prefix is taken' },
      rows: { 0: 'Field name is reserved', 1: 'Unknown target' },
      summary: ['Display field must be text'],
    });
  });
});

async function addField(user: UserEvent, name: string, displayName: string, type: string): Promise<void> {
  await user.click(screen.getByTestId('wizard-add-field-button'));
  const dialog = await screen.findByRole('dialog');
  await user.type(within(dialog).getByLabelText('Name', { exact: true }), name);
  await user.type(within(dialog).getByLabelText('Display name'), displayName);
  await user.selectOptions(within(dialog).getByLabelText('Type'), type);
  await user.click(within(dialog).getByRole('button', { name: 'Add field' }));
  await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull());
}

/** A caller who cannot create object grants: no Authorization step (kn-dev spec p2/04 R15). */
const NO_GRANTS = {
  'profile-object-permissions': { canCreate: false, canRead: true, canEdit: false, canDelete: false },
};

const currentStep = (): string | null | undefined =>
  document.querySelector('[data-testid^="wizard-step-circle-"][aria-current="step"]')?.getAttribute('data-testid');

// Each case types through several steps: slower than one render under a loaded CI node.
describe('collection wizard', { timeout: 15_000 }, () => {
  it('a server error never disables Next', async () => {
    const { user } = renderShell('/collections/new', {
      objectPermissions: NO_GRANTS,
      api: {
        'GET /api/field-types': FIELD_TYPES,
        'GET /api/collections': () => list([]),
        'POST /api/collection-definitions': () =>
          jsonApi(400, {
            errors: [
              {
                status: '400',
                code: 'VALIDATION_FAILED',
                detail: 'Name is taken',
                source: { pointer: '/data/attributes/name' },
              },
              {
                status: '400',
                code: 'VALIDATION_FAILED',
                detail: 'Field name is reserved',
                source: { pointer: '/data/attributes/fields/0/name' },
              },
            ],
          }),
      },
    });
    expect(await screen.findByTestId('collection-wizard-page')).toBeVisible();
    expect(currentStep()).toBe('wizard-step-circle-1');
    expect(screen.getByTestId('wizard-next-button')).toBeDisabled();

    await user.type(screen.getByTestId('wizard-display-name-input'), 'Refused One');
    expect(screen.getByTestId('wizard-name-input')).toHaveValue('refused_one');
    await user.click(screen.getByTestId('wizard-next-button'));
    expect(currentStep()).toBe('wizard-step-circle-2');
    expect(screen.getByTestId('wizard-no-fields')).toBeVisible();
    await addField(user, 'title', 'Title', 'STRING');
    expect(screen.getAllByTestId(/^wizard-field-row-/)).toHaveLength(1);
    await user.click(screen.getByTestId('wizard-next-button'));
    expect(currentStep()).toBe('wizard-step-circle-3');
    await user.click(screen.getByTestId('wizard-create-button'));

    // Back on Basics, the name's error under the name, and Next still enabled.
    await waitFor(() => expect(currentStep()).toBe('wizard-step-circle-1'));
    expect(screen.getByText('Name is taken')).toBeVisible();
    expect(screen.getByTestId('wizard-next-button')).toBeEnabled();
    await user.click(screen.getByTestId('wizard-next-button'));
    expect(screen.getByTestId('wizard-field-row-0')).toHaveTextContent('Field name is reserved');
  });

  it('suggests an unused prefix, preserves an edited choice, and shows the exact server collision without retry', async () => {
    const { user, requests } = renderShell('/collections/new', {
      objectPermissions: NO_GRANTS,
      api: {
        'GET /api/field-types': FIELD_TYPES,
        'GET /api/collections': () =>
          list([{ type: 'collections', id: 'existing', attributes: { name: 'existing', idPrefix: 'foo' } }]),
        'POST /api/collection-definitions': () =>
          jsonApi(409, {
            errors: [
              {
                status: '409',
                code: 'UNIQUE_VIOLATION',
                detail: 'Prefix is already taken',
                source: { pointer: '/data/attributes/idPrefix' },
              },
            ],
          }),
      },
    });
    await user.type(await screen.findByTestId('wizard-display-name-input'), 'Foo Bar');
    const prefix = screen.getByTestId('wizard-id-prefix-input');
    await waitFor(() => expect(prefix).toHaveValue('foa'));
    await user.clear(prefix);
    await user.type(prefix, 'pat');
    expect(screen.getByTestId('wizard-next-button')).toBeDisabled();
    await user.clear(prefix);
    await user.type(prefix, 'xyz');
    await user.clear(screen.getByTestId('wizard-name-input'));
    await user.type(screen.getByTestId('wizard-name-input'), 'other');
    expect(prefix).toHaveValue('xyz');
    await user.click(screen.getByTestId('wizard-next-button'));
    await user.click(screen.getByTestId('wizard-next-button'));
    expect(screen.getByTestId('wizard-review-id-prefix')).toHaveTextContent('xyz');
    await user.click(screen.getByTestId('wizard-create-button'));
    await waitFor(() => expect(currentStep()).toBe('wizard-step-circle-1'));
    expect(screen.getByText('Prefix is already taken')).toBeVisible();
    expect(prefix).toHaveValue('xyz');
    const posts = requests.filter(
      (request) => request.method === 'POST' && request.path === '/api/collection-definitions',
    );
    expect(posts).toHaveLength(1);
    expect(posts[0]?.body).toMatchObject({ data: { attributes: { idPrefix: 'xyz' } } });
    await user.clear(prefix);
    await user.type(prefix, 'xya');
    expect(screen.queryByText('Prefix is already taken')).not.toBeInTheDocument();
  });

  it('offers the text fields as display field and sends the choice in the definition, then opens the detail', async () => {
    const id = '0190a8f2-7b3c-7d4e-8f5a-6b7c8d9e0f1a';
    const { user, router, requests } = renderShell('/collections/new', {
      objectPermissions: NO_GRANTS,
      api: {
        'GET /api/field-types': FIELD_TYPES,
        'GET /api/collections': () => list([]),
        'POST /api/collection-definitions': () =>
          jsonApi(201, {
            data: {
              type: 'collection-definitions',
              id: 'display_test',
              attributes: { name: 'display_test' },
              relationships: { collection: { data: { type: 'collections', id } } },
              links: { self: '/acme-co/api/collection-definitions/display_test' },
            },
          }),
        [`GET /api/collections/${id}`]: () => apiError(503, 'BUSY'),
      },
    });
    await user.type(await screen.findByTestId('wizard-display-name-input'), 'Display Test');
    await user.click(screen.getByTestId('wizard-next-button'));
    await addField(user, 'amount', 'Amount', 'DOUBLE');
    await addField(user, 'label', 'Label', 'STRING');
    await addField(user, 'title', 'Title', 'TEXT');
    await user.click(screen.getByTestId('wizard-next-button'));

    const select = screen.getByTestId('wizard-display-field-select');
    expect(select).toHaveValue('label');
    expect([...select.querySelectorAll('option')].map((o) => o.value)).toEqual(['label', 'title']);
    await user.selectOptions(select, 'title');
    expect(screen.getByTestId('wizard-review-name')).toHaveTextContent('display_test');
    expect(screen.getByTestId('wizard-review-id-prefix')).toHaveTextContent('dis');
    await user.click(screen.getByTestId('wizard-create-button'));

    await waitFor(() => expect(router.state.location.pathname).toBe(`/acme-co/collections/${id}`));
    const define = requests.find((r) => r.method === 'POST');
    expect(define?.path).toBe('/api/collection-definitions');
    expect(define?.body).toMatchObject({ data: { attributes: { idPrefix: 'dis' } } });
    expect(
      (define?.body as { data: { attributes: { displayField?: string } } } | undefined)?.data.attributes.displayField,
    ).toBe('title');
  });

  it('without a text field the display field is None', async () => {
    const { user } = renderShell('/collections/new', {
      objectPermissions: NO_GRANTS,
      api: { 'GET /api/field-types': FIELD_TYPES, 'GET /api/collections': () => list([]) },
    });
    await user.type(await screen.findByTestId('wizard-display-name-input'), 'Numbers');
    await user.click(screen.getByTestId('wizard-next-button'));
    await addField(user, 'amount', 'Amount', 'DOUBLE');
    await user.click(screen.getByTestId('wizard-next-button'));
    const select = screen.getByTestId('wizard-display-field-select');
    expect(select).toBeDisabled();
    expect(select).toHaveDisplayValue('None');
  });

  it('a field name already in the wizard is refused', async () => {
    const { user } = renderShell('/collections/new', {
      api: { 'GET /api/field-types': FIELD_TYPES, 'GET /api/collections': () => list([]) },
    });
    await user.type(await screen.findByTestId('wizard-display-name-input'), 'Dupes');
    await user.click(screen.getByTestId('wizard-next-button'));
    await addField(user, 'title', 'Title', 'STRING');
    await user.click(screen.getByTestId('wizard-add-field-button'));
    const dialog = await screen.findByRole('dialog');
    await user.type(within(dialog).getByLabelText('Name', { exact: true }), 'title');
    await user.type(within(dialog).getByLabelText('Display name'), 'Again');
    await user.selectOptions(within(dialog).getByLabelText('Type'), 'STRING');
    await user.click(within(dialog).getByRole('button', { name: 'Add field' }));
    expect(within(dialog).getByText('Another field already has this name.')).toBeVisible();
    expect(screen.getAllByTestId(/^wizard-field-row-/)).toHaveLength(1);
  });

  it('the Authorization step grants the chosen profiles access, and lists a failed grant', async () => {
    // kn-dev spec p2/04 R15: Basics, Fields, Authorization, Review; one grant per profile with a flag
    const id = '0190a8f2-7b3c-7d4e-8f5a-6b7c8d9e0f1b';
    const profile = (pid: string, name: string) => ({ type: 'profiles', id: pid, attributes: { name } });
    const { user, requests } = renderShell('/collections/new', {
      api: {
        'GET /api/field-types': FIELD_TYPES,
        'GET /api/collections': () => list([]),
        'GET /api/profiles': () => list([profile('p-std', 'Standard User'), profile('p-ro', 'Read Only')]),
        'POST /api/collection-definitions': () =>
          jsonApi(201, {
            data: {
              type: 'collection-definitions',
              id: 'granted',
              attributes: { name: 'granted' },
              relationships: { collection: { data: { type: 'collections', id } } },
            },
          }),
        'POST /api/profile-object-permissions': (request) =>
          JSON.stringify(request.body).includes('p-ro')
            ? apiError(403, 'FORBIDDEN')
            : jsonApi(201, { data: { type: 'profile-object-permissions', id: 'g', attributes: {} } }),
      },
    });
    await user.type(await screen.findByTestId('wizard-display-name-input'), 'Granted');
    await user.click(screen.getByTestId('wizard-next-button'));
    await user.click(screen.getByTestId('wizard-next-button'));
    expect(currentStep()).toBe('wizard-step-circle-3');
    expect(await screen.findByTestId('wizard-authorization-step')).toBeVisible();
    await user.click(await screen.findByRole('checkbox', { name: 'Standard User: Read' }));
    await user.click(screen.getByRole('checkbox', { name: 'Standard User: Create' }));
    await user.click(screen.getByRole('checkbox', { name: 'Read Only: Read' }));
    await user.click(screen.getByTestId('wizard-next-button'));
    expect(currentStep()).toBe('wizard-step-circle-4');
    expect(screen.getByTestId('wizard-review-grants')).toHaveTextContent('Standard User: Read, Create');
    await user.click(screen.getByTestId('wizard-create-button'));

    const failures = await screen.findByTestId('wizard-grant-failures');
    expect(within(failures).getByRole('link', { name: 'Read Only' })).toBeVisible();
    const grants = requests.filter((r) => r.method === 'POST' && r.path === '/api/profile-object-permissions');
    expect(grants.map((r) => r.body)).toEqual([
      {
        data: {
          type: 'profile-object-permissions',
          attributes: { canRead: true, canCreate: true, canEdit: false, canDelete: false },
          relationships: {
            profileId: { data: { type: 'profiles', id: 'p-std' } },
            collectionId: { data: { type: 'collections', id } },
          },
        },
      },
      expect.objectContaining({}),
    ]);
  });
});

it('collection definition writes preserve ordered options and advanced dependency mappings', () => {
  const types = new Map(TYPE_MAP).set('MULTI_PICKLIST', {
    key: 'MULTI_PICKLIST',
    displayName: 'Multi-picklist',
    renderer: 'multi_picklist',
    active: true,
    formatter: null,
    companions: [],
  });
  const picklist = {
    values: [
      { value: 'DE', label: 'Germany' },
      { value: 'old', active: false },
    ],
    restricted: false,
    dependency: { field: 'region', mapping: { EU: ['DE', 'old'] } },
  };
  const body = defineBody(
    { ...EMPTY_BASICS, name: 'tickets', displayName: 'Tickets' },
    [{ ...field('countries', 'MULTI_PICKLIST'), picklist }],
    '',
    types,
  );
  expect(body).toMatchObject({
    data: { attributes: { fields: [{ name: 'countries', type: 'MULTI_PICKLIST', picklist }] } },
  });
});
