import type { FieldTypesAttributes } from '@kn/sdk';
import type { FieldTypeEntry } from '@kn/sdk/react';
import { describe, expect, it } from 'vitest';
import { defineBody, EMPTY_BASICS } from '../blocks/pages/wizard/steps.ts';
import { checkDraft, EMPTY_FIELD, formulaOf, formulaSchema, toDraft } from './fields.ts';

const TYPES = new Map<string, FieldTypeEntry>([
  [
    'derived',
    { key: 'derived', displayName: 'Computed', renderer: 'formula', formatter: null, companions: [], active: true },
  ],
  [
    'amount',
    { key: 'amount', displayName: 'Amount', renderer: 'number', formatter: null, companions: [], active: true },
  ],
]);
const FORMULA = { expression: 'Amount + 9007199254740993', returnType: 'NUMBER' as const };
const DRAFT = { ...EMPTY_FIELD, name: 'Total', displayName: 'Total', type: 'derived', formula: FORMULA };

describe('formula field metadata', () => {
  it('preserves the server expression and result type when editing a field label', () => {
    const draft = toDraft({
      type: 'fields',
      id: 'field',
      links: { self: '/dev/api/fields/field' },
      attributes: { name: 'Total', displayName: 'New label', fieldType: 'derived', formula: FORMULA },
    });
    expect(draft.formula).toEqual(FORMULA);
    expect(formulaOf(draft, TYPES)).toEqual(FORMULA);
    expect(checkDraft(draft, TYPES)).toEqual({});
  });

  it('requires an expression only for the catalog formula editor and rejects malformed stored definitions', () => {
    expect(checkDraft({ ...DRAFT, formula: { expression: '  ', returnType: 'NUMBER' } }, TYPES)).toEqual({
      formula: 'core.field.error.required',
    });
    expect(formulaOf({ ...DRAFT, type: 'amount' }, TYPES)).toBeUndefined();
    const draft = toDraft({
      type: 'fields',
      id: 'field',
      links: { self: '/dev/api/fields/field' },
      attributes: { formula: { expression: '1', returnType: 'HTML' } },
    });
    expect(draft.formula).toBeUndefined();
  });

  it('sends prospective wizard formulas together with their sources without requiring computed values', () => {
    const body = defineBody(
      { ...EMPTY_BASICS, name: 'orders', displayName: 'Orders', idPrefix: 'ord' },
      [
        { ...DRAFT, required: true },
        { ...EMPTY_FIELD, name: 'Amount', displayName: 'Amount', type: 'amount', formula: FORMULA },
      ],
      '',
      TYPES,
    );
    expect(body).toMatchObject({
      data: {
        attributes: {
          fields: [
            { name: 'Total', type: 'derived', required: false, formula: FORMULA },
            { name: 'Amount', type: 'amount', required: false },
          ],
        },
      },
    });
    const fields = (body as { data: { attributes: { fields: Record<string, unknown>[] } } }).data.attributes.fields;
    expect(fields[1]).not.toHaveProperty('formula');
  });
  it('derives preview types from storage and computed return metadata rather than presentation', () => {
    const base: FieldTypeEntry = {
      key: 'amount',
      displayName: 'Amount',
      renderer: 'number',
      formatter: null,
      companions: [],
      active: true,
    };
    const types = new Map<
      string,
      FieldTypeEntry & { storageType?: FieldTypesAttributes['storageType']; many?: boolean }
    >([
      ['amount', { ...base, storageType: 'decimal', formatter: 'currency' }],
      ['json', { ...base, storageType: 'json', renderer: 'text' }],
      ['many', { ...base, storageType: 'string', many: true }],
      ['derived', { ...base, renderer: 'formula' }],
    ]);
    expect(
      formulaSchema(
        [
          { ...DRAFT, required: true },
          { ...EMPTY_FIELD, name: 'Price', type: 'amount', required: true },
          { ...EMPTY_FIELD, name: 'Payload', type: 'json' },
          { ...EMPTY_FIELD, name: 'Tags', type: 'many' },
          { ...EMPTY_FIELD, name: 'Unknown', type: 'missing' },
        ],
        types,
      ),
    ).toEqual({
      Total: { type: 'NUMBER', nullable: true },
      Price: { type: 'NUMBER', nullable: false },
      Payload: { type: 'JSON', nullable: true },
      Tags: { type: 'JSON', nullable: true },
    });
  });
});
