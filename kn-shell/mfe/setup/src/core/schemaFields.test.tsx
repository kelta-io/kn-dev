// kn-dev spec p8/40 R4, R31, R32: `kn.config-editor` draws the attributes a type's own schema says
// name fields or hold formulas, read from kn-protocol's schemas as core serves them.
import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { screen, waitFor, within } from '@testing-library/react';
import { describe, expect, it } from 'vitest';
import { type ApiRequest, jsonApi } from '../../../../src/testing/shell.tsx';
import { ConfigEditor } from '../blocks/config/ConfigEditor.tsx';
import { renderBlock } from '../testing.tsx';
import { schemaFieldsOf } from './schemaFields.tsx';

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
    expect(named('metrics')).toEqual(['dimensions', 'filter', 'measure', 'timeField']);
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
