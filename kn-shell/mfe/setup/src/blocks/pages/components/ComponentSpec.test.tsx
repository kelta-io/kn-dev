import { screen, waitFor, within } from '@testing-library/react';
import { describe, expect, it } from 'vitest';
import { type ApiHandler, apiError, jsonApi } from '../../../../../../src/testing/shell.tsx';
import { renderPart } from '../../../testing.tsx';
import { ComponentSpec, callbackProp, propRows, SECTIONS, typeLabel } from './ComponentSpec.tsx';
import { DependantsList } from './DependantsList.tsx';

const ID = '0190a8f2-7b3c-7d4e-8f5a-6b7c8d9e0f1b';
const DEPENDANTS = '/api/admin/config/types/components/items/kn.record-list/dependants';

const LIST = {
  key: 'kn.record-list',
  displayName: 'Record list',
  description: 'A collection’s records.',
  category: 'data',
  icon: 'table',
  version: '1.2.0',
  placements: ['route'],
  codeExport: { module: '@kn/blocks', name: 'RecordList' },
  propsSchema: {
    type: 'object',
    required: ['collection', 'routes'],
    additionalProperties: false,
    properties: {
      collection: { type: 'string', title: 'Collection', 'x-kn-bindable': true },
      routes: {
        type: 'object',
        additionalProperties: false,
        required: ['list'],
        properties: { list: { type: 'string', description: 'The list route.' } },
      },
      columns: { type: 'array', items: { type: 'string' } },
      filters: {
        type: 'array',
        items: { type: 'object', properties: { control: { enum: ['select', 'text'] } }, additionalProperties: false },
      },
      pageSize: { type: 'integer', default: 25 },
    },
  },
  events: [],
  slots: [],
  testIds: { root: 'record-list', parts: [{ id: 'row-{index}', description: 'A row.' }] },
  a11y: { pattern: 'table', keyboard: [{ keys: 'Tab', action: 'Moves between rows.' }], notes: 'Rows are links.' },
};

const BUTTON = {
  ...LIST,
  key: 'kn.button',
  displayName: 'Button',
  placements: [],
  codeExport: { module: '@kn/ui', name: 'Button' },
  propsSchema: { type: 'object', properties: {}, additionalProperties: false },
  events: [{ name: 'click', description: 'Activated.', payloadSchema: null }],
  slots: [{ name: 'children', description: 'The label.', multiple: true }],
  testIds: { root: null, parts: [] },
  a11y: { pattern: 'button', keyboard: [], notes: null },
};

const record = (attributes: Record<string, unknown>) => () =>
  jsonApi(200, { data: { type: 'components', id: ID, attributes } });
const dependants = (items: { configType: string; key: string }[]) => () =>
  jsonApi(200, {
    data: items.map((item) => ({
      type: 'config-items',
      id: `${item.configType}/${item.key}`,
      attributes: { ...item, provenance: 'core', modified: false, personal: false, inTree: false, content: {} },
      links: { self: '/api/admin/config/types' },
      meta: { distance: 1 },
    })),
    meta: { found: true, transitiveCount: items.length },
  });

const ITEMS = '/api/admin/config/types/components/items';
const provenance = (value: string) => () =>
  jsonApi(200, {
    data: [
      {
        type: 'config-items',
        id: 'components/kn.record-list',
        attributes: { configType: 'components', key: 'kn.record-list', provenance: value, modified: false },
        links: { self: '/api/admin/config/types' },
      },
    ],
  });

function api(overrides: Record<string, ApiHandler> = {}): Record<string, ApiHandler> {
  return {
    [`GET /api/components/${ID}`]: record(LIST),
    [`GET ${DEPENDANTS}`]: dependants([]),
    [`GET ${ITEMS}`]: provenance('core'),
    ...overrides,
  };
}

const NODE = { testId: 'view-node-n', nodeId: 'n', storageKey: 'test/n', slots: {}, on: {}, pending: false, form: {} };

/** The seeded `core.components.detail` view's blocks: each section, then what uses the component. */
const renderShell = (path: string, options: Parameters<typeof renderPart>[1]) => {
  const id = path.split('/').at(-1) ?? '';
  return renderPart(
    <>
      {SECTIONS.map((section) => (
        <ComponentSpec key={section} {...NODE} props={{ id, section }} />
      ))}
      <DependantsList {...NODE} props={{ configType: 'components', id, recordsRoute: 'core.resources.records' }} />
    </>,
    options,
  );
};

describe('kn.component-spec and kn.dependants-list', () => {
  it('shows every section of a placed component, nested props as dotted paths', async () => {
    renderShell(`/components/${ID}`, { api: api() });
    const summary = await screen.findByTestId('component-summary');
    expect(summary).toHaveTextContent('kn.record-list');
    expect(summary).toHaveTextContent('1.2.0');
    expect(summary).toHaveTextContent('Page (route)');
    expect(summary).toHaveTextContent("import { RecordList } from '@kn/blocks'");
    const props = screen.getByTestId('component-props');
    expect(within(props).getByTestId('prop-collection')).toHaveTextContent('Yes');
    expect(within(props).getByTestId('prop-routes.list')).toHaveTextContent('The list route.');
    expect(within(props).getByTestId('prop-columns')).toHaveTextContent('string[]');
    expect(within(props).getByTestId('prop-filters[].control')).toHaveTextContent('"select" | "text"');
    expect(within(props).getByTestId('prop-pageSize')).toHaveTextContent('25');
    expect(screen.getByTestId('component-test-ids')).toHaveTextContent('row-{index}');
    expect(screen.getByTestId('component-a11y')).toHaveTextContent('table');
    expect(screen.getByTestId('component-events')).toHaveTextContent('None');
    expect(screen.getByTestId('component-slots')).toHaveTextContent('None');
    expect(
      await within(screen.getByTestId('component-used-by')).findByText('Nothing uses this component.'),
    ).toBeVisible();
    for (const id of ['summary', 'props', 'events', 'slots', 'test-ids', 'a11y', 'used-by']) {
      expect(within(screen.getByTestId(`component-${id}`)).getByRole('heading', { level: 2 })).toBeVisible();
    }
  });

  it('says a code-only component is code only, with its events and slots', async () => {
    renderShell(`/components/${ID}`, { api: api({ [`GET /api/components/${ID}`]: record(BUTTON) }) });
    const summary = await screen.findByTestId('component-summary');
    expect(summary).toHaveTextContent('Code only');
    expect(summary).toHaveTextContent("import { Button } from '@kn/ui'");
    expect(screen.getByTestId('event-click')).toHaveTextContent('onClick');
    expect(screen.getByTestId('slot-children')).toBeVisible();
    expect(within(screen.getByTestId('component-props')).getByText('None')).toBeVisible();
  });

  it('lists what uses the component from the config graph', async () => {
    const { requests } = renderShell(`/components/${ID}`, {
      api: api({
        [`GET ${DEPENDANTS}`]: dependants([
          { configType: 'ui-routes', key: 'core.app.records' },
          { configType: 'ui-routes', key: 'core.collections' },
        ]),
      }),
    });
    const usedBy = await screen.findByTestId('component-used-by');
    await waitFor(() => expect(usedBy).toHaveTextContent('core.app.records'));
    expect(usedBy).toHaveTextContent('core.collections');
    expect(within(usedBy).getAllByRole('link')).toHaveLength(2);
    expect(requests.find((r) => r.path === DEPENDANTS)?.query.get('maxDepth')).toBe('1');
  });

  it('renders the not-found page in place for an unknown id', async () => {
    renderShell(`/components/${ID}`, {
      api: api({ [`GET /api/components/${ID}`]: () => apiError(404, 'NOT_FOUND') }),
    });
    expect((await screen.findAllByTestId('not-found-page')).length).toBeGreaterThan(0);
  });

  it('component-source names the module and version, or Kelta', async () => {
    const core = renderShell(`/components/${ID}`, { api: api() });
    expect(await screen.findByTestId('component-source')).toHaveTextContent(/^Kelta$/);
    expect(core.requests.find((r) => r.path === ITEMS)?.query.get('filter[key]')).toBe('kn.record-list');
    expect(core.requests.some((r) => r.path === '/api/tenant-modules')).toBe(false);
    core.unmount();

    const module = renderShell(`/components/${ID}`, {
      api: api({
        [`GET ${ITEMS}`]: provenance('module:acc-example'),
        'GET /api/tenant-modules': () =>
          jsonApi(200, {
            data: [
              {
                type: 'tenant-modules',
                id: '0193f5b0-1c2d-7e3f-8a4b-5c6d7e8f9a0b',
                attributes: { moduleId: 'acc-example', version: '1.1.0' },
                links: { self: '/api/tenant-modules/0193f5b0-1c2d-7e3f-8a4b-5c6d7e8f9a0b' },
              },
            ],
          }),
      }),
    });
    expect(await screen.findByTestId('component-source')).toHaveTextContent('Provided by acc-example 1.1.0');
    expect(module.requests.find((r) => r.path === '/api/tenant-modules')?.query.get('filter[moduleId]')).toBe(
      'acc-example',
    );
  });

  it('labels types and callbacks', () => {
    expect(typeLabel({ type: ['string', 'null'] })).toBe('string | null');
    expect(typeLabel({ anyOf: [{ type: 'string' }, { type: 'array', items: { type: 'integer' } }] })).toBe(
      'string | integer[]',
    );
    expect(typeLabel({ const: 'a' })).toBe('"a"');
    expect(typeLabel({})).toBe('any');
    expect(callbackProp('rowClick')).toBe('onRowClick');
    expect(propRows({ properties: { a: { type: 'object', properties: { b: {} } } }, required: ['a'] })).toEqual([
      { path: 'a', type: 'object', required: true, defaultValue: '', bindable: false, description: '' },
      { path: 'a.b', type: 'any', required: false, defaultValue: '', bindable: false, description: '' },
    ]);
  });
});
