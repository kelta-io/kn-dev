// The Reporting page (kn-dev spec p11/07 R24, R25) on a fake API that keeps the rows it is sent.
import { BlocksProvider, useBlocks } from '@kn/blocks';
import type { ViewComponentProps } from '@kn/blocks/view-runtime';
import { act, screen, waitFor, within } from '@testing-library/react';
import { useState } from 'react';
import { afterEach, describe, expect, it } from 'vitest';
import settingSeed from '../../../../../../kn-core/metadata/system/platform/setting-definitions.json';
import routeSeed from '../../../../../../kn-core/metadata/system/records/ui-routes.json';
import viewSeed from '../../../../../../kn-core/metadata/system/records/ui-views.json';
import { toRouteRow } from '../../../../../src/boot/loads.ts';
import { type ApiHandler, apiError, jsonApi, list, viewRender } from '../../../../../src/testing/shell.tsx';
import { renderBlock, renderSetup } from '../../testing.tsx';
import { Reporting } from './Reporting.tsx';
import { domainsOf, inheritedOf, limitOf } from './reporting.ts';
import { forgetUnsaved } from './unsaved.ts';

const ADMIN = { MANAGE_REPORTS: true, CUSTOMIZE_APPLICATION: true, MANAGE_LLM_MODELS: true, VIEW_SETUP: true };
const PERSONAL = 'reports.ai.leave-out-personal';
const PAGES = 'reports.files.max-pages';
const DOMAINS = 'reports.copies.allowed-domains';

interface SeedDefinition {
  readonly key: string;
  readonly default: unknown;
  readonly writePermission?: string;
}
const DEFINITIONS = (settingSeed as unknown as { readonly records: readonly SeedDefinition[] }).records.filter(
  ({ key }) => key.startsWith('reports.'),
);
const ROWS = routeSeed.records
  .map((attributes, index) => toRouteRow({ id: `route-${index}`, attributes }))
  .filter((row) => row !== null);

const USAGE = {
  type: 'report-usage',
  id: 'rep-1',
  attributes: {
    name: 'orders-by-month',
    displayName: 'Orders by month',
    ownerName: null,
    runs: 1200,
    people: null,
    failures: 4,
    medianMs: 2500,
    longestMs: 65_000,
    databaseMs: null,
    rowsRead: 40_000,
  },
};

/** Profiles, their grants and the tenant's own setting values, kept as the page writes them. */
function server(values: Readonly<Record<string, unknown>> = {}) {
  const grants = new Map([['g-built-in', { profile: 'p-system', permission: 'CREATE_REPORTS' }]]);
  grants.set('g-sales', { profile: 'p-sales', permission: 'CREATE_REPORTS' });
  const stored = new Map(Object.entries(values).map(([key, value]) => [key, { id: `own-${key}`, value }]));
  const value = (own: readonly [string, { readonly id: string; readonly value: unknown }]) => ({
    type: 'setting-values',
    id: own[1].id,
    attributes: { key: own[0], scope: 'tenant', value: own[1].value },
  });
  const routes: Record<string, ApiHandler> = {
    'GET /api/profiles': () =>
      list([
        { type: 'profiles', id: 'p-sales', attributes: { name: 'Sales', isSystem: false } },
        { type: 'profiles', id: 'p-system', attributes: { name: 'Standard User', isSystem: true } },
      ]),
    'GET /api/profile-system-permissions': () =>
      list(
        [...grants].map(([id, grant]) => ({
          type: 'profile-system-permissions',
          id,
          attributes: { permissionName: grant.permission },
          relationships: { profileId: { data: { type: 'profiles', id: grant.profile } } },
        })),
      ),
    'POST /api/profile-system-permissions': ({ body }) => {
      const { data } = body as {
        data: {
          attributes: { permissionName: string };
          relationships: { profileId: { data: { id: string } } };
        };
      };
      const grant = { profile: data.relationships.profileId.data.id, permission: data.attributes.permissionName };
      const id = `g-${grant.profile}-${grant.permission}`;
      grants.set(id, grant);
      return jsonApi(201, { data: { type: 'profile-system-permissions', id, attributes: {} } });
    },
    'DELETE /api/profile-system-permissions/g-sales': () => {
      grants.delete('g-sales');
      return jsonApi(204);
    },
    'GET /api/admin/settings': () =>
      jsonApi(200, {
        data: DEFINITIONS.map((definition) => ({
          type: 'effective-settings',
          id: definition.key,
          attributes: {
            key: definition.key,
            value: stored.has(definition.key) ? stored.get(definition.key)?.value : definition.default,
            source: { scope: stored.has(definition.key) ? 'tenant' : 'default' },
            definition: { writePermission: 'CUSTOMIZE_APPLICATION', ...definition },
          },
        })),
      }),
    [`GET /api/admin/settings/${PAGES}`]: () =>
      jsonApi(200, {
        data: {
          type: 'effective-settings',
          id: PAGES,
          attributes: {
            key: PAGES,
            chain: [
              { scope: 'tenant', set: true, value: stored.get(PAGES)?.value },
              { scope: 'tier', set: false },
              { scope: 'platform', set: true, value: 80 },
              { scope: 'default', value: 100 },
            ],
          },
        },
      }),
    'GET /api/admin/setting-values': () => list([...stored].map(value)),
    'POST /api/admin/setting-values': ({ body }) => {
      const { key, value: sent } = (body as { data: { attributes: { key: string; value: unknown } } }).data.attributes;
      const own = { id: `own-${key}`, value: sent };
      stored.set(key, own);
      return jsonApi(201, { data: value([key, own]) });
    },
    [`DELETE /api/admin/setting-values/own-${PAGES}`]: () => {
      stored.delete(PAGES);
      return jsonApi(204);
    },
    'GET /api/admin/report-usage': () => jsonApi(200, { data: [USAGE] }),
  };
  return { routes, grants, stored };
}

const PROPS = {
  profileRoute: 'core.profiles.detail',
  reportsRoute: 'core.app.reports',
  schedulesRoute: 'core.app.report-schedules',
};
function open(api: Readonly<Record<string, ApiHandler>>, options: Parameters<typeof renderBlock>[2] = {}) {
  const view = renderBlock(Reporting, PROPS, { rows: ROWS, system: ADMIN, ...options, api });
  const writes = () =>
    view.requests.filter(({ method }) => method !== 'GET').map(({ method, path }) => `${method} ${path}`);
  return { ...view, writes };
}
const box = (name: string) => screen.findByRole('checkbox', { name });
const saveButton = () => screen.getByRole('button', { name: 'Save' });

afterEach(() => act(forgetUnsaved));

describe('kn.reporting-setup', () => {
  it('shows every part, with its words and links', async () => {
    const view = open(server().routes);
    expect(await box('Sales: Create')).toBeChecked();
    expect(await box('Sales: Send copies')).not.toBeChecked();
    const table = screen.getByTestId('reporting-access-table');
    expect(
      within(table)
        .getAllByRole('columnheader')
        .map((cell) => cell.textContent),
    ).toEqual(['Profile', 'Create', 'Share with people', 'Publish to everyone', 'Export', 'Send copies']);
    expect(within(table).getByRole('rowheader', { name: 'Sales' })).toBeVisible();
    expect(
      screen.getByText('Nobody can report on records or fields they cannot open, whatever is ticked here.'),
    ).toBeVisible();
    expect(await screen.findByRole('switch', { name: 'Leave out personal data' })).toBeChecked();
    expect(screen.getByRole('switch', { name: 'Summaries of reports' })).toHaveAccessibleDescription(/never a record/);
    expect(screen.getByRole('textbox', { name: 'Rows in an export' })).toHaveAccessibleDescription('At most 50,000.');
    expect(screen.getByRole('link', { name: 'All reports' })).toBeVisible();
    expect(screen.getByRole('link', { name: 'All schedules' })).toBeVisible();
    await screen.findByTestId('reporting-usage-table');
    expect(saveButton()).toBeDisabled();
    expect(view.container.textContent).not.toContain('core.reporting.');
  });

  it("keeps a built-in profile's boxes off and links to the profile to copy", async () => {
    open(server().routes);
    const create = await box('Standard User: Create');
    expect(create).toBeChecked();
    expect(create).toBeDisabled();
    expect(create).toHaveAccessibleDescription(/Copy the profile to change what it may do/);
    expect(screen.getByRole('link', { name: 'Standard User' })).toBeVisible();
    expect(await box('Sales: Create')).toBeEnabled();
  });

  it('keeps what was saved, shows one refusal at its control, and then sends only that one', async () => {
    const fake = server();
    let refuse = true;
    const create = fake.routes['POST /api/profile-system-permissions'] as ApiHandler;
    const view = open({
      ...fake.routes,
      'POST /api/profile-system-permissions': (request) =>
        refuse && JSON.stringify(request.body).includes('SHARE_REPORTS')
          ? apiError(403, 'FORBIDDEN', 'You may not give this permission.')
          : create(request),
    });
    await view.user.click(await box('Sales: Create'));
    await view.user.click(await box('Sales: Share with people'));
    await view.user.click(await box('Sales: Export'));
    await view.user.click(await screen.findByRole('switch', { name: 'Summaries of reports' }));
    await view.user.click(saveButton());

    expect(await screen.findByText(/1 change was not saved/)).toBeVisible();
    const share = await box('Sales: Share with people');
    expect(share).toBeChecked();
    expect(share).toBeInvalid();
    expect(share).toHaveAccessibleDescription('You may not give this permission.');
    expect(screen.getAllByRole('alert')).toHaveLength(1);
    expect(await box('Sales: Create')).not.toBeChecked();
    expect(await box('Sales: Export')).toBeChecked();
    expect(screen.getByRole('switch', { name: 'Summaries of reports' })).toBeChecked();
    expect(view.writes()).toEqual([
      'DELETE /api/profile-system-permissions/g-sales',
      'POST /api/profile-system-permissions',
      'POST /api/profile-system-permissions',
      'POST /api/admin/setting-values',
    ]);

    refuse = false;
    await view.user.click(saveButton());
    expect(await screen.findByText('Saved')).toBeVisible();
    expect(view.writes().slice(4)).toEqual(['POST /api/profile-system-permissions']);
    expect([...fake.grants.values()].map(({ permission }) => permission)).toContain('SHARE_REPORTS');
    expect(screen.queryByRole('alert')).toBeNull();
    expect(saveButton()).toBeDisabled();
  });

  // Acting as someone, and the end of it, changes who the tab is without a reload (R25).
  it('shows nobody what another person left', async () => {
    let become = (_next: string): void => undefined;
    const Page = (props: ViewComponentProps) => {
      const blocks = useBlocks();
      const [id, setId] = useState('u1');
      become = setId;
      return (
        <BlocksProvider {...blocks} userId={id}>
          <Reporting key={id} {...props} />
        </BlocksProvider>
      );
    };
    const view = renderBlock(Page, PROPS, { rows: ROWS, system: ADMIN, api: server().routes });
    await view.user.click(await box('Sales: Export'));
    expect(saveButton()).toBeEnabled();
    act(() => become('u2'));
    expect(await box('Sales: Export')).not.toBeChecked();
    expect(saveButton()).toBeDisabled();
  });

  // A saved permission makes the workspace read the page again, which mounts it anew during the save.
  it('keeps what was refused when the page is mounted anew', async () => {
    let again = (): void => undefined;
    const Anew = (props: ViewComponentProps) => {
      const [times, setTimes] = useState(0);
      again = () => setTimes((before) => before + 1);
      return <Reporting key={times} {...props} />;
    };
    const fake = server();
    const create = fake.routes['POST /api/profile-system-permissions'] as ApiHandler;
    const { user } = renderBlock(Anew, PROPS, {
      rows: ROWS,
      system: ADMIN,
      api: {
        ...fake.routes,
        'POST /api/profile-system-permissions': (request) => {
          act(() => again());
          return JSON.stringify(request.body).includes('SHARE_REPORTS')
            ? apiError(403, 'FORBIDDEN', 'You may not give this permission.')
            : create(request);
        },
      },
    });
    await user.click(await box('Sales: Share with people'));
    await user.click(await box('Sales: Export'));
    await user.click(saveButton());
    expect(await screen.findByText(/1 change was not saved/)).toBeVisible();
    const share = await box('Sales: Share with people');
    expect(share).toBeChecked();
    expect(share).toHaveAccessibleDescription('You may not give this permission.');
    expect(await box('Sales: Export')).toBeChecked();
    expect(saveButton()).toBeEnabled();
  });

  it.each([
    ['GET /api/profile-system-permissions', 'You may not see which profiles hold these permissions.', 1],
    ['GET /api/admin/settings', 'You may not see these settings.', 2],
    ['GET /api/admin/report-usage', 'You may not see how reports are used.', 1],
  ])('a 403 on %s leaves the other parts working', async (route, words, times) => {
    const fake = server();
    const view = open({ ...fake.routes, [route]: () => apiError(403, 'FORBIDDEN') });
    await waitFor(() => expect(screen.getAllByText(words)).toHaveLength(times));
    if (route !== 'GET /api/profile-system-permissions') {
      await view.user.click(await box('Sales: Export'));
      await view.user.click(saveButton());
      expect(await screen.findByText('Saved')).toBeVisible();
    } else {
      await view.user.click(await screen.findByRole('switch', { name: 'Ask for a report in words' }));
      await view.user.click(saveButton());
      await waitFor(() => expect(fake.stored.get('reports.ai.drafts')?.value).toBe(true));
    }
    if (route !== 'GET /api/admin/report-usage') {
      expect(await screen.findByTestId('reporting-usage-table')).toBeVisible();
    }
  });

  it('asks before personal data may go to the model', async () => {
    const fake = server();
    const view = open(fake.routes);
    const personal = await screen.findByRole('switch', { name: 'Leave out personal data' });
    await view.user.click(personal);
    await view.user.click(within(await screen.findByRole('alertdialog')).getByRole('button', { name: 'Keep it on' }));
    expect(personal).toBeChecked();
    expect(saveButton()).toBeDisabled();

    await view.user.click(personal);
    await view.user.click(within(await screen.findByRole('alertdialog')).getByRole('button', { name: 'Turn off' }));
    expect(personal).not.toBeChecked();
    expect(view.writes()).toEqual([]);
    await view.user.click(saveButton());
    await waitFor(() => expect(fake.stored.get(PERSONAL)?.value).toBe(false));
  });

  it('checks a limit against the inherited value, and gives the inherited one back', async () => {
    const fake = server({ [PAGES]: 40 });
    const view = open(fake.routes);
    const pages = await screen.findByRole('textbox', { name: 'Pages in a PDF' });
    expect(pages).toHaveValue('40');
    expect(pages).toHaveAccessibleDescription('At most 80.');
    await view.user.clear(pages);
    await view.user.type(pages, '90');
    await view.user.click(saveButton());
    await waitFor(() => expect(pages).toBeInvalid());
    expect(pages).toHaveAccessibleDescription('At most 80. Enter a whole number from 1 to 80.');
    expect(view.writes()).toEqual([]);

    await view.user.clear(pages);
    await view.user.type(pages, '80');
    expect(pages).toBeValid();
    await view.user.click(saveButton());
    await waitFor(() => expect(view.writes()).toEqual([`DELETE /api/admin/setting-values/own-${PAGES}`]));
  });

  it('takes the outside domains one on a line', async () => {
    const fake = server();
    const view = open(fake.routes);
    const domains = await screen.findByRole('textbox', { name: 'Outside domains' });
    await view.user.type(domains, 'Example.com\nnot a_domain');
    await view.user.click(saveButton());
    await waitFor(() => expect(domains).toHaveAccessibleDescription(/Not a domain: not, a_domain/));
    await view.user.clear(domains);
    await view.user.type(domains, 'Example.com\nreports.example.com');
    await view.user.click(saveButton());
    await waitFor(() => expect(fake.stored.get(DOMAINS)?.value).toEqual(['example.com', 'reports.example.com']));
  });

  it('shows what the person may not change, off', async () => {
    open(server().routes, {
      system: { MANAGE_REPORTS: true, CUSTOMIZE_APPLICATION: true },
      objectPermissions: {
        'profile-system-permissions': { canRead: true, canCreate: false, canEdit: false, canDelete: false },
      },
    });
    expect(await box('Sales: Create')).toBeDisabled();
    // The model's settings have a permission of their own.
    expect(await screen.findByRole('switch', { name: 'Ask for a report in words' })).toBeDisabled();
    expect(screen.getByRole('textbox', { name: 'Pages in a PDF' })).toBeEnabled();
  });

  it('opens without the permission to manage reports, and says what it leaves out', async () => {
    const view = open(server().routes, { system: { VIEW_SETUP: true, CUSTOMIZE_APPLICATION: true } });
    expect(await screen.findByRole('textbox', { name: 'Pages in a PDF' })).toBeEnabled();
    expect(screen.getByText('You may not see how reports are used.')).toBeVisible();
    expect(screen.getByText('You may not see the lists of all reports and all schedules.')).toBeVisible();
    expect(screen.queryByRole('link', { name: 'All reports' })).toBeNull();
    expect(view.requests.some(({ path }) => path === '/api/admin/report-usage')).toBe(false);
  });

  it('shows the slowest reports, and never a count that could name one reader', async () => {
    const view = open(server().routes);
    const row = within(await screen.findByTestId('reporting-usage-table')).getByRole('row', {
      name: /Orders by month/,
    });
    expect(
      within(row)
        .getAllByRole('cell')
        .map((cell) => cell.textContent),
    ).toEqual(['Everyone', '2.5 s', '1 min 5 s', 'Not known', '40,000', '1,200', 'fewer than 3', '4']);
    expect(screen.getByText(/Messages, previews and flows are not counted/)).toBeVisible();
    await view.user.selectOptions(screen.getByRole('combobox', { name: 'Period' }), 'Last 30 days');
    expect(await screen.findByRole('heading', { name: 'Slowest in the last 30 days' })).toBeVisible();
    const queries = view.requests.filter(({ path }) => path === '/api/admin/report-usage').map(({ query }) => query);
    expect(queries.map((query) => [query.get('filter[days]'), query.get('page[size]')])).toEqual([
      ['7', '10'],
      ['30', '10'],
    ]);
  });

  it('says when nobody ran a report', async () => {
    open({ ...server().routes, 'GET /api/admin/report-usage': () => jsonApi(200, { data: [] }) });
    expect(await screen.findByText('Nobody ran a report in this period.')).toBeVisible();
  });

  it('opens at its seeded route and asks before unsaved changes are left', async () => {
    const definition = viewSeed.records.find(({ name }) => name === 'core.reporting')?.definition;
    const view = renderSetup('/reporting', {
      rows: ROWS,
      system: { ...ADMIN, MANAGE_USERS: true },
      api: {
        ...server().routes,
        'GET /api/ui-views/core.reporting/render': () => viewRender('core.reporting', 'setup', definition),
      },
    });
    await view.user.click(await box('Sales: Export'));
    expect(screen.getByRole('link', { name: 'Sales' })).toHaveAttribute(
      'href',
      expect.stringMatching(/\/profiles\/p-sales$/),
    );
    await view.user.click(screen.getByRole('link', { name: 'All reports' }));
    expect(await screen.findByRole('alertdialog')).toHaveTextContent('Your changes to this page are not saved.');
    expect(view.router.state.location.pathname).toMatch(/\/reporting$/);
  });
});

describe('the rules', () => {
  it('finds the inherited value below the tenant', () => {
    const own = { scope: 'tenant', set: true, value: 1 };
    expect(inheritedOf([own, { scope: 'tier', set: true, value: 2 }, { scope: 'default', value: 3 }])).toBe(2);
    expect(inheritedOf([own, { scope: 'tier', set: false }, { scope: 'default', value: 3 }])).toBe(3);
  });

  it('reads limits and domains as typed', () => {
    const range = { min: 1, max: 80 };
    expect(['', '0', '1.5', '81', ' 80 '].map((typed) => limitOf(typed, range))).toEqual([null, null, null, null, 80]);
    expect(domainsOf(' Example.com\n\nexample.com, reports.example.com')).toEqual([
      'example.com',
      'reports.example.com',
    ]);
  });
});
