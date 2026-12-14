// `core.org-node-provision` (kn-dev spec p9/13 R16; p9/12 R7–R14), on a mocked API: p9/12's
// endpoints are built in parallel.
import { screen, waitFor, within } from '@testing-library/react';
import { describe, expect, it } from 'vitest';
import { type ApiHandler, type ApiRequest, apiError, jsonApi, SEED_ROUTES } from '../../../../../src/testing/shell.tsx';
import { renderBlock } from '../../testing.tsx';
import { OrgNodeProvision } from './OrgNodeProvision.tsx';

const PARENT = '019a3d6e-5f00-7c3a-9b1e-4d2f8a6c0a01';
const CREATED = '019a3d6e-5f00-7c3a-9b1e-4d2f8a6c0a99';
/** A route with an `:id`, standing in for the node page the view names. */
const NODE_ROUTE = SEED_ROUTES.find((row) => row.name === 'core.users.detail');
const ADMIN = { VIEW_SETUP: true, MANAGE_ORG_TREE: true, MANAGE_USERS: true };

const templates = () =>
  jsonApi(200, {
    data: [
      {
        type: 'org-node-templates',
        id: 't-customer',
        attributes: { name: 'customer', displayName: 'Customer', nodeType: 'customer', adminProfile: 'node-admin' },
      },
      {
        type: 'org-node-templates',
        id: 't-region',
        attributes: { name: 'region', displayName: 'Region', nodeType: 'region', adminProfile: null },
      },
      {
        type: 'org-node-templates',
        id: 't-site',
        attributes: { name: 'site', displayName: 'Site', nodeType: 'site', adminProfile: null },
      },
    ],
  });
const types = () =>
  jsonApi(200, {
    data: [
      { type: 'org-node-types', id: 'ty1', attributes: { name: 'customer', allowedParents: ['reseller', 'root'] } },
      { type: 'org-node-types', id: 'ty2', attributes: { name: 'region', allowedParents: ['root'] } },
      { type: 'org-node-types', id: 'ty3', attributes: { name: 'site', allowedParents: ['customer', 'reseller'] } },
    ],
  });
const parent = () =>
  jsonApi(200, { data: { type: 'org-nodes', id: PARENT, attributes: { name: 'Reseller A', nodeType: 'reseller' } } });

function setup(
  options: { readonly system?: Record<string, boolean>; readonly post?: ApiHandler; readonly withRoute?: boolean } = {},
) {
  return renderBlock(
    OrgNodeProvision,
    { parent: PARENT, ...(options.withRoute === false ? {} : { nodeRoute: NODE_ROUTE?.name }) },
    {
      system: options.system ?? ADMIN,
      api: {
        'GET /api/org-node-templates': templates,
        'GET /api/org-node-types': types,
        [`GET /api/org-nodes/${PARENT}`]: parent,
        'POST /api/org-node-provisions': options.post ?? (() => apiError(500, 'INTERNAL')),
      },
    },
  );
}

const posts = (requests: readonly ApiRequest[]) =>
  requests.filter((request) => request.method === 'POST' && request.path === '/api/org-node-provisions');

async function fill(
  user: ReturnType<typeof setup>['user'],
  template: string,
  extra: () => Promise<void> = async () => {},
) {
  await user.type(await screen.findByTestId('org-node-provision-name'), 'Customer One');
  await user.selectOptions(screen.getByTestId('org-node-provision-template'), template);
  await extra();
  await user.click(screen.getByTestId('org-node-provision-submit'));
}

describe('core.org-node-provision', () => {
  it("offers only templates the parent's type allows", async () => {
    const { requests } = setup();
    const select = await screen.findByTestId('org-node-provision-template');
    const offered = within(select)
      .getAllByRole('option')
      .map((option) => option.getAttribute('value'))
      .filter((value) => value !== '');
    // `region` may sit only below the root; the parent is a reseller.
    expect(offered).toEqual(['t-customer', 't-site']);
    const node = requests.find((request) => request.path === `/api/org-nodes/${PARENT}`);
    expect(node?.query.get('fields[org-nodes]')).toBe('name,nodeType');
    // The admin fields only for a template with an adminProfile, and only with MANAGE_USERS.
    expect(screen.queryByTestId('org-node-provision-admin')).toBeNull();
  });

  it('offers nothing and reads nothing without MANAGE_ORG_TREE, and says when no template fits', async () => {
    const denied = setup({ system: { VIEW_SETUP: true } });
    expect(await screen.findByTestId('org-node-provision-not-allowed')).toBeVisible();
    expect(denied.requests.some((request) => request.path.startsWith('/api/org-node'))).toBe(false);
    denied.unmount();

    renderBlock(
      OrgNodeProvision,
      { parent: PARENT },
      {
        system: ADMIN,
        api: {
          'GET /api/org-node-templates': templates,
          'GET /api/org-node-types': types,
          [`GET /api/org-nodes/${PARENT}`]: () =>
            jsonApi(200, { data: { type: 'org-nodes', id: PARENT, attributes: { name: 'Site 9', nodeType: 'site' } } }),
        },
      },
    );
    expect(await screen.findByTestId('org-node-provision-none')).toHaveTextContent('Site 9');
  });

  it('shows a refused externalKey at its field', async () => {
    const view = setup({
      post: () =>
        jsonApi(403, {
          errors: [
            {
              status: '403',
              code: 'FORBIDDEN',
              detail: 'Only the root sets an external key.',
              source: { pointer: '/data/attributes/externalKey' },
            },
          ],
        }),
    });
    // The hint is always there: the block does not guess the caller's binding.
    expect(await screen.findByText(/Only the top of your organization sets an external key/)).toBeVisible();
    await fill(view.user, 't-site', () =>
      view.user.type(screen.getByTestId('org-node-provision-external-key'), 'ext-1'),
    );
    const field = screen.getByTestId('org-node-provision-external-key');
    await waitFor(() => expect(field).toHaveAttribute('aria-invalid', 'true'));
    expect(screen.getByText('Only the root sets an external key.')).toBeVisible();
    expect(screen.queryByTestId('org-node-provision-form-error')).toBeNull();
    expect(posts(view.requests)).toHaveLength(1);
  });

  it('posts one provision and opens the node', async () => {
    const view = setup({
      post: () =>
        jsonApi(201, {
          data: {
            type: 'org-node-provisions',
            id: CREATED,
            attributes: { seedCount: 0, settingCount: 0 },
            relationships: { orgNode: { data: { type: 'org-nodes', id: CREATED } } },
          },
        }),
    });
    await fill(view.user, 't-customer', async () => {
      await view.user.type(screen.getByTestId('org-node-provision-description'), 'First customer');
      await view.user.type(screen.getByTestId('org-node-provision-external-key'), 'crm-42');
      // The template names an admin profile and the caller holds MANAGE_USERS.
      expect(screen.getByTestId('org-node-provision-admin')).toBeVisible();
      await view.user.type(screen.getByTestId('org-node-provision-admin-email'), 'ada@example.com');
      await view.user.type(screen.getByTestId('org-node-provision-admin-first-name'), 'Ada');
    });
    await waitFor(() => expect(posts(view.requests)).toHaveLength(1));
    expect(posts(view.requests)[0]?.body).toEqual({
      data: {
        type: 'org-node-provisions',
        attributes: {
          name: 'Customer One',
          description: 'First customer',
          externalKey: 'crm-42',
          admin: { email: 'ada@example.com', firstName: 'Ada' },
        },
        relationships: {
          template: { data: { type: 'org-node-templates', id: 't-customer' } },
          parent: { data: { type: 'org-nodes', id: PARENT } },
        },
      },
    });
    await waitFor(() => expect(view.router.state.location.pathname).toBe(`/users/${CREATED}`));
  });

  it('leaves the admin out without MANAGE_USERS', async () => {
    const view = setup({
      system: { VIEW_SETUP: true, MANAGE_ORG_TREE: true },
      post: () => jsonApi(201, { data: { type: 'org-node-provisions', id: CREATED } }),
    });
    await fill(view.user, 't-customer');
    expect(screen.queryByTestId('org-node-provision-admin')).toBeNull();
    await waitFor(() => expect(posts(view.requests)).toHaveLength(1));
    const body = posts(view.requests)[0]?.body as { data: { attributes: Record<string, unknown> } };
    expect(body.data.attributes).toEqual({ name: 'Customer One' });
  });

  it('shows errors at their pointers and does not retry', async () => {
    const view = setup({
      post: () =>
        jsonApi(400, {
          errors: [
            {
              status: '400',
              code: 'VALIDATION_FAILED',
              detail: 'Name is too long.',
              source: { pointer: '/data/attributes/name' },
            },
            {
              status: '400',
              code: 'parentTypeNotAllowed',
              detail: 'A site cannot sit below this node.',
              source: { pointer: '/data/relationships/parent' },
            },
            {
              status: '400',
              code: 'reference',
              detail: 'Unknown template.',
              source: { pointer: '/data/relationships/template' },
            },
          ],
        }),
    });
    await fill(view.user, 't-site');
    await waitFor(() => expect(screen.getByTestId('org-node-provision-name')).toHaveAttribute('aria-invalid', 'true'));
    expect(screen.getByText('Name is too long.')).toBeVisible();
    expect(screen.getByTestId('org-node-provision-template')).toHaveAttribute('aria-invalid', 'true');
    // The parent has no field: its refusal is the form's.
    expect(screen.getByTestId('org-node-provision-form-error')).toHaveTextContent('A site cannot sit below this node.');
    expect(posts(view.requests)).toHaveLength(1);
    expect(view.router.state.location.pathname).toBe('/');
  });

  it('never sends a lost answer again', async () => {
    const view = setup({ post: () => Promise.reject(new TypeError('Failed to fetch')) });
    await fill(view.user, 't-site', () =>
      view.user.type(screen.getByTestId('org-node-provision-external-key'), 'crm-7'),
    );
    expect(await screen.findByText(/We lost the answer/)).toBeVisible();
    // The button stays off: a second send with the same key would be refused, without one a duplicate.
    expect(screen.getByTestId('org-node-provision-submit')).toBeDisabled();
    await new Promise((resolve) => setTimeout(resolve, 50));
    expect(posts(view.requests)).toHaveLength(1);
  });
});
