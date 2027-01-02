// kn-dev spec p8/43 R1–R6 and p8/40 R4, R31, R32: `kn.config-editor` draws the attributes of a type
// from its own schema, read from kn-protocol's schemas as core serves them.
import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { screen, waitFor, within } from '@testing-library/react';
import { describe, expect, it } from 'vitest';
import { type ApiHandler, type ApiRequest, apiError, jsonApi, list } from '../../../../src/testing/shell.tsx';
import { ConfigEditor } from '../blocks/config/ConfigEditor.tsx';
import { renderBlock } from '../testing.tsx';
import { schemaFieldsOf, schemaStartsOf } from './schemaFields.tsx';

const typeSchema = (type: string): Record<string, unknown> =>
  JSON.parse(
    readFileSync(
      join(import.meta.dirname, `../../../../../kn-protocol/schemas/config/types/${type}.v1.schema.json`),
      'utf8',
    ),
  );
const named = (type: string) => Object.keys(schemaFieldsOf(type, typeSchema(type))).sort();

describe('schemaFieldsOf', () => {
  it('finds the attributes that name fields or hold a formula, through references', () => {
    expect(named('list-views')).toEqual(expect.arrayContaining(['columns', 'filters', 'groupBy', 'sort']));
    expect(named('metrics')).toEqual(expect.arrayContaining(['dimensions', 'filter', 'measure', 'timeField']));
    expect(named('approval-processes')).toEqual(
      expect.arrayContaining(['condition', 'fieldUpdates', 'steps', 'submitterField']),
    );
    expect(named('seal-rules')).toContain('condition');
    const actions = schemaFieldsOf('ui-record-actions', typeSchema('ui-record-actions'));
    expect(actions.config?.collection).toEqual({ name: 'collection', byId: false });
    expect(actions.visibleWhen?.surface).toBe('display-rule');
    // A type whose formulas no surface is known for keeps its text.
    expect(named('retention-policies')).not.toContain('condition');
    expect(schemaFieldsOf('metrics', undefined)).toEqual({});
  });

  it('inlines references and leaves one into itself alone', () => {
    const schema = {
      $id: 'x:root',
      properties: {
        tree: { $ref: 'x:tree', 'x-kn-field-type': 'JSON' },
        plain: { type: 'string' },
      },
      $defs: {
        tree: {
          $id: 'x:tree',
          $ref: '#/$defs/node',
          $defs: {
            node: {
              type: 'object',
              properties: {
                field: { type: 'string', 'x-kn-ref': { type: 'fields', by: 'key', within: 'self' } },
                child: { $ref: '#/$defs/node' },
              },
            },
          },
        },
      },
    };
    const found = schemaFieldsOf('anything', schema);
    expect(Object.keys(found)).toEqual(['tree']);
    expect(found.tree?.schema.properties?.child).toEqual({ $ref: '#/$defs/node' });
  });
});

const ID = '0190a8f2-7b3c-7d4e-8f5a-6b7c8d9e0f1a';
const field = (name: string, type: string, extra: object = {}) => ({ name, displayName: null, type, ...extra });
const definition = (name: string, fields: readonly object[]) => () =>
  jsonApi(200, {
    data: {
      type: 'collection-definitions',
      id: name,
      attributes: {
        name,
        displayName: name,
        systemCollection: false,
        readOnly: false,
        displayField: 'name',
        kind: 'config',
        tenancy: 'tenant',
        fields,
      },
    },
  });
const FIELD_TYPES = [
  { key: 'STRING', renderer: 'text', storageType: 'TEXT', filterOperators: ['eq', 'neq', 'contains'] },
  { key: 'DOUBLE', renderer: 'number', storageType: 'DOUBLE', filterOperators: ['eq', 'gt'] },
  { key: 'JSON', renderer: 'json', storageType: 'JSONB', filterOperators: [] },
];

describe('the fields a schema draws (kn-dev spec p8/43)', () => {
  const root = {
    $id: 'x:type',
    required: ['shape'],
    properties: {
      choice: { type: 'string', enum: ['a', 'b'], 'x-kn-field-type': 'STRING' },
      picked: { type: 'string', 'x-kn-field-type': 'STRING', 'x-kn-ref': { type: 'apis', by: 'key' } },
      byId: { type: 'string', 'x-kn-field-type': 'MASTER_DETAIL', 'x-kn-ref': { type: 'apis', by: 'id' } },
      plain: { type: 'string', 'x-kn-field-type': 'STRING' },
      kept: { enum: ['a'], 'x-kn-field-type': 'STRING', readOnly: true },
      free: { title: 'Free', 'x-kn-field-type': 'JSON' },
      meta: { $ref: 'x:meta', title: 'Meta', 'x-kn-field-type': 'JSON' },
      shape: { $ref: 'x:shape', 'x-kn-field-type': 'JSON' },
    },
    $defs: {
      meta: {
        $id: 'x:meta',
        title: 'A schema',
        type: 'object',
        properties: { type: { type: 'string' }, items: { $ref: '#' } },
      },
      shape: {
        $id: 'x:shape',
        type: 'object',
        properties: {
          body: { anyOf: [{ type: 'null' }, { $ref: 'x:meta' }], title: 'Body' },
          limit: { anyOf: [{ type: 'null' }, { type: 'integer' }] },
        },
      },
    },
  };
  const found = schemaFieldsOf('anything', root);

  it('draws choices, references by key and structured values, and nothing else', () => {
    expect(Object.keys(found).sort()).toEqual(['choice', 'picked', 'shape']);
    expect(found.shape?.schema.properties?.limit?.type).toEqual(['integer', 'null']);
    expect(schemaStartsOf('anything', root)).toEqual({ shape: {} });
  });

  it('a field without a schema stays JSON text', () => {
    expect(found.free).toBeUndefined();
    expect(schemaFieldsOf('connectors', typeSchema('connectors')).retry).toBeUndefined();
  });

  it('a schema that refers to its own root stays JSON text', () => {
    expect(found.meta).toBeUndefined();
    expect(named('message-templates')).not.toContain('variables');
    // Inside a drawn value it is a member without a schema: its words, and JSON text.
    const operations = schemaFieldsOf('apis', typeSchema('apis')).operations?.schema;
    const path = operations?.items?.properties?.parameters?.properties?.path;
    expect(path?.properties).toBeUndefined();
    expect(path?.type).toBeUndefined();
  });
});

const TYPE = 'gadgets';
/** The editor of one `gadgets` item whose type has `properties`; answers what the server was sent. */
function editGadget({
  properties,
  required = [],
  stored,
  api = {},
}: {
  readonly properties: Readonly<Record<string, Readonly<Record<string, unknown>>>>;
  readonly required?: readonly string[];
  /** Absent: a new item. */
  readonly stored?: Readonly<Record<string, unknown>>;
  readonly api?: Readonly<Record<string, ApiHandler>>;
}) {
  const sent: Record<string, unknown>[] = [];
  const answer = (request: ApiRequest) => {
    sent.push((request.body as { data: { attributes: Record<string, unknown> } }).data.attributes);
    return jsonApi(200, { data: { type: TYPE, id: ID, attributes: stored ?? {} } }, { ETag: '"v2"' });
  };
  const view = renderBlock(
    ConfigEditor,
    {
      configType: TYPE,
      listRoute: 'core.config',
      recordRoute: 'core.config.record',
      ...(stored === undefined ? { mode: 'new' } : { id: ID }),
    },
    {
      api: {
        'GET /api/field-types': () =>
          jsonApi(200, {
            data: FIELD_TYPES.map((type) => ({ type: 'field-types', id: type.key, attributes: type })),
            meta: { page: { total: FIELD_TYPES.length } },
            links: { self: '/acme-co/api/field-types' },
          }),
        [`GET /api/admin/config/types/${TYPE}`]: () =>
          jsonApi(200, {
            data: {
              type: 'config-types',
              id: TYPE,
              attributes: { name: TYPE, displayName: 'Gadgets', schema: { $id: 'x:gadgets', properties, required } },
            },
          }),
        [`GET /api/collection-definitions/${TYPE}`]: definition(
          TYPE,
          Object.entries(properties).map(([name, property]) =>
            field(name, String(property['x-kn-field-type']), {
              displayName: property.title,
              required: required.includes(name),
            }),
          ),
        ),
        [`GET /api/${TYPE}/${ID}`]: () =>
          jsonApi(200, { data: { type: TYPE, id: ID, attributes: stored ?? {} } }, { ETag: '"v1"' }),
        [`PATCH /api/${TYPE}/${ID}`]: answer,
        [`POST /api/${TYPE}`]: answer,
        ...api,
      },
    },
  );
  return { ...view, sent, save: () => view.user.click(screen.getByRole('button', { name: 'Save' })) };
}
const items =
  (type: string, rows: readonly Readonly<Record<string, unknown>>[]): ApiHandler =>
  () =>
    list(
      rows.map((attributes, index) => ({ type, id: `${type}-${index}`, attributes })),
      `/api/${type}`,
    );
const text = (title: string, extra: object = {}) => ({ type: 'string', title, 'x-kn-field-type': 'STRING', ...extra });

describe('kn.config-editor draws from the schema (kn-dev spec p8/43)', () => {
  it('a stored value the enum lacks stays offered', async () => {
    const { user, sent, save } = editGadget({
      properties: { mode: text('Mode', { enum: ['fast', 'slow'] }), name: text('Name') },
      required: ['mode'],
      stored: { mode: 'legacy', name: 'one' },
    });
    const select = await screen.findByRole('combobox', { name: /^Mode/ });
    expect(select).toHaveValue('legacy');
    // A required choice offers no empty one once it holds a value.
    expect(
      within(select)
        .getAllByRole('option')
        .map((option) => option.textContent),
    ).toEqual(['legacy', 'fast', 'slow']);
    await user.selectOptions(select, 'slow');
    expect(within(select).queryByRole('option', { name: 'legacy' })).toBeNull();
    await save();
    await waitFor(() => expect(sent).toEqual([{ mode: 'slow' }]));
  });

  const credential = text('Credential', {
    'x-kn-ref': { type: 'credentials', by: 'key', credentialTypes: ['api-key'] },
  });

  it('offers only credentials of the allowed types', async () => {
    const { user, sent, save } = editGadget({
      properties: { credential },
      stored: { credential: null },
      api: {
        'GET /api/credentials': items('credentials', [
          { name: 'mail-key', displayName: 'Mail service', credentialType: 'api-key' },
          { name: 'repo', displayName: 'Repository', credentialType: 'github-token' },
          { name: 'bare', credentialType: 'api-key' },
        ]),
      },
    });
    const picker = await screen.findByRole('combobox', { name: /^Credential/ });
    await user.click(picker);
    await waitFor(() =>
      expect(screen.getAllByRole('option').map((option) => option.textContent)).toEqual([
        'bare',
        'Mail service (mail-key)',
      ]),
    );
    await user.click(screen.getByRole('option', { name: 'Mail service (mail-key)' }));
    expect(picker).toHaveValue('Mail service (mail-key)');
    await save();
    await waitFor(() => expect(sent).toEqual([{ credential: 'mail-key' }]));
  });

  it('a target the caller may not read leaves a text box that says so', async () => {
    const { user, sent, save } = editGadget({
      properties: { credential },
      stored: { credential: 'old' },
      api: { 'GET /api/credentials': () => apiError(403, 'FORBIDDEN') },
    });
    const box = await screen.findByRole('textbox', { name: /^Credential/ });
    expect(box).toHaveValue('old');
    expect(box).toHaveAccessibleDescription(/choices could not be read/);
    await user.clear(box);
    await user.type(box, 'mail-key');
    await save();
    await waitFor(() => expect(sent).toEqual([{ credential: 'mail-key' }]));
  });

  const list2 = (title: string) => ({
    type: 'array',
    title,
    'x-kn-field-type': 'JSON',
    items: { type: 'string', title: 'Value' },
  });

  it('an emptied list is [] when required and null when not', async () => {
    const { user, sent, save } = editGadget({
      properties: { needed: list2('Needed'), spare: list2('Spare'), same: list2('Same') },
      required: ['needed'],
      stored: { needed: ['a'], spare: ['b'], same: ['c'] },
    });
    await user.click(await screen.findByRole('button', { name: 'Remove Needed 1' }));
    await user.click(screen.getByRole('button', { name: 'Remove Spare 1' }));
    await save();
    // The untouched list is not sent (R6).
    await waitFor(() => expect(sent).toEqual([{ needed: [], spare: null }]));
  });

  const settings = {
    type: 'object',
    title: 'Settings',
    'x-kn-field-type': 'JSON',
    properties: { size: { type: 'integer', title: 'Size' }, extra: { title: 'Extra' } },
  };

  it('keeps members the schema does not name', async () => {
    const { user, sent, save } = editGadget({
      properties: { settings },
      stored: { settings: { size: 1, later: { a: [1] } } },
    });
    const size = await screen.findByRole('spinbutton', { name: 'Size' });
    await user.clear(size);
    await user.type(size, '2');
    await save();
    await waitFor(() => expect(sent).toEqual([{ settings: { size: 2, later: { a: [1] } } }]));
  });

  it('text that does not parse is an error and is not sent', async () => {
    const { user, sent, save } = editGadget({
      properties: { settings, free: { title: 'Free', 'x-kn-field-type': 'JSON' } },
      stored: { settings: { size: 1 }, free: null },
    });
    // A field without a schema, then a member without one.
    const free = await screen.findByRole('textbox', { name: 'Free' });
    await user.type(free, '[[1');
    await save();
    expect(free).toHaveAccessibleDescription(/valid JSON/i);
    await user.clear(free);
    const extra = screen.getByRole('textbox', { name: 'Extra' });
    await user.type(extra, '[[1');
    expect(extra).toHaveAccessibleDescription(/valid JSON/i);
    await user.clear(screen.getByRole('spinbutton', { name: 'Size' }));
    await user.type(screen.getByRole('spinbutton', { name: 'Size' }), '2');
    await save();
    expect(await screen.findByRole('group', { name: 'Settings' })).toHaveTextContent(/valid JSON/i);
    expect(sent).toEqual([]);
    await user.type(extra, ']');
    await save();
    await waitFor(() => expect(sent).toEqual([{ settings: { size: 2, extra: [1] } }]));
  });

  it('keeps the members the new schema also has', async () => {
    const schemaOf = (...names: string[]) => ({
      type: 'object',
      properties: Object.fromEntries(names.map((name) => [name, { type: 'string', title: name.toUpperCase() }])),
    });
    const { user, sent, save } = editGadget({
      properties: {
        kind: text('Kind', { 'x-kn-ref': { type: 'kinds', by: 'key' } }),
        options: {
          title: 'Options',
          'x-kn-field-type': 'JSON',
          'x-kn-schema-from': { ref: 'kind', pointer: '/optionsSchema' },
        },
      },
      api: {
        'GET /api/kinds': items('kinds', [
          { key: 'first', displayName: 'First', optionsSchema: schemaOf('both', 'one') },
          { key: 'second', displayName: 'Second', optionsSchema: schemaOf('both', 'two') },
          { key: 'none', displayName: 'Nothing', optionsSchema: schemaOf() },
        ]),
      },
    });
    expect(await screen.findByText('Choose Kind first')).toBeVisible();
    const choose = async (name: RegExp) => {
      await user.click(screen.getByRole('combobox', { name: 'Kind' }));
      await user.click(await screen.findByRole('option', { name }));
    };
    await choose(/^First/);
    await user.type(await screen.findByRole('textbox', { name: 'BOTH' }), 'x');
    await user.type(screen.getByRole('textbox', { name: 'ONE' }), 'y');
    await choose(/^Second/);
    expect(await screen.findByRole('textbox', { name: 'TWO' })).toHaveValue('');
    expect(screen.getByRole('textbox', { name: 'BOTH' })).toHaveValue('x');
    await save();
    await waitFor(() => expect(sent).toEqual([{ kind: 'second', options: { both: 'x' } }]));
    await choose(/^Nothing/);
    expect(await screen.findByText('Nothing to set')).toBeVisible();
  });
});

describe('kn.config-editor with a schema that names fields', () => {
  it('picks fields and edits a filter as rows, and saves what was picked', async () => {
    const patches: ApiRequest[] = [];
    const attributes = {
      name: 'open',
      collection: 'orders',
      filter: { stage: { eq: 'open' } },
      dimensions: [{ field: 'gone' }],
    };
    const { user } = renderBlock(
      ConfigEditor,
      { configType: 'metrics', id: ID, listRoute: 'core.config', recordRoute: 'core.config.record' },
      {
        api: {
          'GET /api/field-types': () =>
            jsonApi(200, {
              data: FIELD_TYPES.map((type) => ({ type: 'field-types', id: type.key, attributes: type })),
              meta: { page: { total: FIELD_TYPES.length } },
              links: { self: '/acme-co/api/field-types' },
            }),
          'GET /api/admin/config/types/metrics': () =>
            jsonApi(200, {
              data: {
                type: 'config-types',
                id: 'metrics',
                attributes: { name: 'metrics', schema: typeSchema('metrics') },
              },
            }),
          'GET /api/collection-definitions/metrics': definition('metrics', [
            field('name', 'STRING', { required: true }),
            field('collection', 'STRING'),
            field('timeField', 'STRING', { displayName: 'Time field' }),
            field('filter', 'JSON', { displayName: 'Filter' }),
            field('dimensions', 'JSON', { displayName: 'Dimensions' }),
          ]),
          'GET /api/collection-definitions/orders': definition('orders', [
            field('name', 'STRING', { displayName: 'Name' }),
            field('stage', 'STRING', { displayName: 'Stage' }),
            field('total', 'DOUBLE', { displayName: 'Total' }),
          ]),
          [`GET /api/metrics/${ID}`]: () =>
            jsonApi(200, { data: { type: 'metrics', id: ID, attributes } }, { ETag: '"v1"' }),
          [`PATCH /api/metrics/${ID}`]: (request) => {
            patches.push(request);
            return jsonApi(200, { data: { type: 'metrics', id: ID, attributes } }, { ETag: '"v2"' });
          },
        },
      },
    );
    // The stored condition is a row, not JSON.
    await waitFor(() => expect(screen.getByTestId('filter-field-0')).toHaveTextContent('Stage'));
    // A field the collection no longer has stays, by its stored name (R8).
    expect(await screen.findByRole('button', { name: /gone, not a known field/ })).toBeInTheDocument();
    const time = (await screen.findByText('Time field')).parentElement as HTMLElement;
    await user.click(within(time).getByTestId('field-binder-chip'));
    await user.click(await screen.findByTestId('field-binder-row-total'));
    await user.click(screen.getByRole('button', { name: 'Save' }));
    await waitFor(() => expect(patches).toHaveLength(1));
    const sent = ((patches[0] as ApiRequest).body as { data: { attributes: Record<string, unknown> } }).data.attributes;
    expect(sent.timeField).toBe('total');
    expect(sent.filter ?? attributes.filter).toEqual({ stage: { eq: 'open' } });
    expect(sent.dimensions ?? attributes.dimensions).toEqual([{ field: 'gone' }]);
  });
});
