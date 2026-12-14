// `core.org-node-invite` (kn-dev spec p9/07 R20, R21, R34), on a mocked API.
import { screen, waitFor, within } from '@testing-library/react';
import { describe, expect, it } from 'vitest';
import { type ApiHandler, type ApiRequest, apiError, jsonApi, SEED_ROUTES } from '../../../../../src/testing/shell.tsx';
import { renderBlock } from '../../testing.tsx';
import { OrgNodeInvite, refusalsByField } from './OrgNodeInvite.tsx';

const NODE_A1 = '019a3d6e-5f00-7c3a-9b1e-4d2f8a6c0a11';
const PROFILE = '019a3d6e-5f00-7c3a-9b1e-4d2f8a6c0b01';
const INVITED = '019a3d6e-5f00-7c3a-9b1e-4d2f8a6c0a99';
/** A route with an `:id`, standing in for the person page the view names. */
const PERSON_ROUTE = SEED_ROUTES.find((row) => row.name === 'core.users.detail');
const ADMIN = { VIEW_SETUP: true, MANAGE_USERS: true };

const profiles = () =>
  jsonApi(200, {
    data: [
      { type: 'assignable-profiles', id: PROFILE, attributes: { name: 'Customer Member', description: null } },
      { type: 'assignable-profiles', id: 'p-2', attributes: { name: 'Customer Viewer', description: null } },
    ],
  });
const nodes = () => jsonApi(200, { data: [{ type: 'org-nodes', id: NODE_A1, attributes: { name: 'Customer A1' } }] });

function setup(options: { readonly system?: Record<string, boolean>; readonly post?: ApiHandler } = {}) {
  return renderBlock(
    OrgNodeInvite,
    { personRoute: PERSON_ROUTE?.name },
    {
      system: options.system ?? ADMIN,
      api: {
        'GET /api/assignable-profiles': profiles,
        'GET /api/org-nodes': nodes,
        'POST /api/org-node-invitations': options.post ?? (() => apiError(500, 'INTERNAL')),
      },
    },
  );
}

const posts = (requests: readonly ApiRequest[]) =>
  requests.filter((request) => request.method === 'POST' && request.path === '/api/org-node-invitations');

async function fill(user: ReturnType<typeof setup>['user'], extra: () => Promise<void> = async () => {}) {
  await user.type(await screen.findByTestId('org-node-invite-email'), 'ada@example.com');
  await user.click(screen.getByTestId('org-node-invite-org-node'));
  await user.type(screen.getByTestId('org-node-invite-org-node'), 'A1');
  await user.click(await screen.findByRole('option', { name: 'Customer A1' }));
  await user.selectOptions(screen.getByTestId('org-node-invite-profile'), PROFILE);
  await extra();
  await user.click(screen.getByTestId('org-node-invite-submit'));
}

describe('core.org-node-invite', () => {
  it('offers the assignable profiles and searches nodes in reach by name', async () => {
    const view = setup();
    const select = await screen.findByTestId('org-node-invite-profile');
    const offered = within(select)
      .getAllByRole('option')
      .map((option) => option.getAttribute('value'))
      .filter((value) => value !== '');
    expect(offered).toEqual([PROFILE, 'p-2']);
    expect(view.requests.find((r) => r.path === '/api/assignable-profiles')?.query.get('page[size]')).toBe('200');
    await view.user.click(screen.getByTestId('org-node-invite-org-node'));
    await view.user.type(screen.getByTestId('org-node-invite-org-node'), 'A1');
    expect(await screen.findByRole('option', { name: 'Customer A1' })).toBeVisible();
    await waitFor(() =>
      expect(
        view.requests
          .filter((r) => r.path === '/api/org-nodes')
          .at(-1)
          ?.query.get('filter[name][icontains]'),
      ).toBe('A1'),
    );
    const search = view.requests.filter((r) => r.path === '/api/org-nodes').at(-1);
    expect(search?.query.get('fields[org-nodes]')).toBe('name');
  });

  it('reads nothing without MANAGE_USERS', async () => {
    const view = setup({ system: { VIEW_SETUP: true, MANAGE_ORG_TREE: true } });
    expect(await screen.findByTestId('org-node-invite-not-allowed')).toBeVisible();
    expect(view.requests.some((request) => request.path.startsWith('/api/'))).toBe(false);
  });

  it("posts one invitation and opens the person's page", async () => {
    const view = setup({
      post: () =>
        jsonApi(202, {
          data: {
            type: 'org-node-invitations',
            id: '019a3d6e-5f00-7c3a-9b1e-4d2f8a6c0c01',
            relationships: {
              user: { data: { type: 'users', id: INVITED } },
              orgAssignment: { data: { type: 'org-assignments', id: '019a3d6e-5f00-7c3a-9b1e-4d2f8a6c0d01' } },
            },
          },
        }),
    });
    await fill(view.user, async () => {
      await view.user.type(screen.getByTestId('org-node-invite-first-name'), 'Ada');
      await view.user.selectOptions(screen.getByTestId('org-node-invite-user-type'), 'PORTAL');
    });
    await waitFor(() => expect(posts(view.requests)).toHaveLength(1));
    expect(posts(view.requests)[0]?.body).toEqual({
      data: {
        type: 'org-node-invitations',
        attributes: { email: 'ada@example.com', firstName: 'Ada', userType: 'PORTAL' },
        relationships: {
          orgNode: { data: { type: 'org-nodes', id: NODE_A1 } },
          profile: { data: { type: 'profiles', id: PROFILE } },
        },
      },
    });
    await waitFor(() => expect(view.router.state.location.pathname).toBe(`/users/${INVITED}`));
  });

  it('shows refusals at their fields and does not retry', async () => {
    const view = setup({
      post: () =>
        jsonApi(403, {
          errors: [
            {
              status: '403',
              code: 'ORG_NODE_NOT_BELOW',
              detail: 'Invite to a place below yours.',
              source: { pointer: '/data/relationships/orgNode' },
            },
            {
              status: '403',
              code: 'PROFILE_NOT_ASSIGNABLE',
              detail: 'You may not grant this profile.',
              source: { pointer: '/data/relationships/profile' },
            },
          ],
        }),
    });
    await fill(view.user);
    await waitFor(() => expect(screen.getByText('Invite to a place below yours.')).toBeVisible());
    expect(screen.getByText('You may not grant this profile.')).toBeVisible();
    expect(screen.getByTestId('org-node-invite-profile')).toHaveAttribute('aria-invalid', 'true');
    expect(screen.queryByTestId('org-node-invite-form-error')).toBeNull();
    expect(posts(view.requests)).toHaveLength(1);
    expect(view.router.state.location.pathname).toBe('/');
  });

  it('never sends a lost answer again', async () => {
    const view = setup({ post: () => Promise.reject(new TypeError('Failed to fetch')) });
    await fill(view.user);
    expect(await screen.findByText(/We lost the answer/)).toBeVisible();
    expect(screen.getByTestId('org-node-invite-submit')).toBeDisabled();
    expect(posts(view.requests)).toHaveLength(1);
  });

  it('puts a refusal with no field on the form', () => {
    expect(refusalsByField([{ code: 'NODE_ADMIN_SELF', detail: 'Not yourself.' }])).toEqual({ form: 'Not yourself.' });
    expect(refusalsByField([{ detail: 'Bad email.', source: { pointer: '/data/attributes/email' } }])).toEqual({
      email: 'Bad email.',
    });
  });
});
