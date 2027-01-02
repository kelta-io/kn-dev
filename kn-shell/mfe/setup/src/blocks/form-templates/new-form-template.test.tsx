// The form half of the New page (kn-dev spec p6/17 R36).
import { useApi } from '@kn/sdk/react';
import { useT } from '@kn/ui';
import { useQueryClient } from '@tanstack/react-query';
import { screen, waitFor } from '@testing-library/react';
import { type ReactNode, useState } from 'react';
import { describe, expect, it } from 'vitest';
import { type ApiHandler, apiError, jsonApi } from '../../../../../src/testing/shell.tsx';
import { renderPart } from '../../testing.tsx';
import { detailOf } from '../flows/model.ts';
import { INSPECTION } from './fixtures.ts';
import { createFormTemplate, EMPTY_FORM, isFormReady, NewFormFields } from './NewFormTemplate.tsx';

/** The page's part: its name, collection and key, and the Create button. */
function Host({ collection = 'memberships' }: { readonly collection?: string }): ReactNode {
  const t = useT();
  const api = useApi();
  const queries = useQueryClient();
  const [form, setForm] = useState(EMPTY_FORM);
  const [error, setError] = useState<string | undefined>(undefined);
  const [id, setId] = useState('');
  return (
    <>
      <NewFormFields pdf collection={collection} value={form} onChange={setForm} sourceError={error} />
      <button
        type="button"
        disabled={!isFormReady(form, true)}
        onClick={() =>
          void createFormTemplate(api, queries, t, {
            ...form,
            label: 'Membership',
            collection,
            key: 'membership',
          }).then(setId, (refusal: unknown) => setError(detailOf(refusal)))
        }
      >
        {'Create'}
      </button>
      <output>{id}</output>
    </>
  );
}

const field = (name: string, target?: string) => ({
  name,
  displayName: name[0]?.toUpperCase() + name.slice(1),
  type: target === undefined ? 'STRING' : 'LOOKUP',
  required: false,
  systemMaintained: false,
  ...(target === undefined ? {} : { reference: { target } }),
});
const schema = (name: string, fields: unknown[]) => () =>
  jsonApi(200, {
    data: { type: 'collection-definitions', id: name, attributes: { name, displayName: name, kind: 'data', fields } },
  });

const render = (fields: unknown[], overrides: Record<string, ApiHandler> = {}) =>
  renderPart(<Host />, {
    api: {
      'GET /api/collection-definitions/memberships': schema('memberships', fields),
      'GET /api/collection-definitions/users': schema('users', [field('email')]),
      'POST /api/form-template-inspections': () =>
        jsonApi(201, {
          data: { type: 'form-template-inspections', id: 'fti_1', attributes: { ...INSPECTION, pages: [] } },
        }),
      'POST /api/form-templates': () => jsonApi(201, { data: { type: 'form-templates', id: 'fte_1', attributes: {} } }),
      ...overrides,
    },
  });
const PDF = new File(['a form'], 'form.pdf', { type: 'application/pdf' });
const create = () => screen.getByRole('button', { name: 'Create' });

describe('the form half of the New page', () => {
  it('reads the PDF through core and creates an inactive template', async () => {
    const { user, requests } = render([field('number'), field('member', 'users')]);
    expect(create()).toBeDisabled();
    // The one path to a user is chosen without asking, and says who can change it.
    await waitFor(() => expect(screen.getByLabelText('Signer')).toHaveValue('member'));
    expect(screen.getByTestId('form-editor-signer-fields')).toHaveTextContent('Member (memberships)');
    await user.upload(screen.getByLabelText('PDF form'), PDF);
    await user.click(create());
    await screen.findByText('fte_1');
    const sent = requests.find((request) => request.path === '/api/form-templates')?.body;
    expect(sent).toMatchObject({
      data: {
        type: 'form-templates',
        attributes: {
          key: 'membership',
          label: 'Membership',
          collection: 'memberships',
          active: false,
          signer: 'member',
          source: btoa('a form'),
          fields: [{ name: 'fullName' }],
        },
      },
    });
  });

  it('asks when several paths lead to a user', async () => {
    const { user } = render([field('member', 'users'), field('sponsor', 'users')]);
    await screen.findByRole('option', { name: 'Sponsor' });
    await user.upload(screen.getByLabelText('PDF form'), PDF);
    expect(create()).toBeDisabled();
    await user.selectOptions(screen.getByLabelText('Signer'), 'sponsor');
    expect(create()).toBeEnabled();
  });

  it('says so when nobody could sign', async () => {
    render([field('number')]);
    expect(await screen.findByRole('alert')).toHaveTextContent('nobody could sign');
    expect(create()).toBeDisabled();
  });

  it('creates nothing when core cannot read the file', async () => {
    const { user, requests } = render([field('member', 'users')], {
      'POST /api/form-template-inspections': () => apiError(400, 'formSourceUnreadable', 'This is not a PDF'),
    });
    await waitFor(() => expect(screen.getByLabelText('Signer')).toHaveValue('member'));
    await user.upload(screen.getByLabelText('PDF form'), PDF);
    await user.click(create());
    expect(await screen.findByRole('alert')).toHaveTextContent('This is not a PDF');
    expect(requests.some((request) => request.path === '/api/form-templates')).toBe(false);
  });
});
