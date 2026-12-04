import type { CollectionSchema, CollectionSchemaField, ViewDefinition, ViewDefinitionComponentNode } from '@kn/sdk';
import { isAuditField } from './fields.ts';
import compiled from './view-runtime/compiled.json' with { type: 'json' };

/** At most this many key fields under the title (kn-dev spec ops/ui-ledger R22, R23). */
export const MAX_HIGHLIGHTS = 6;

/**
 * Field types a key fields strip cannot show in one line: long text, documents, JSON and places.
 * They stay in the Details tab.
 */
const LONG_TYPES: ReadonlySet<string> = new Set(['TEXT', 'RICH_TEXT', 'JSON', 'ARRAY', 'ENTITLEMENTS', 'GEOLOCATION']);

function versionOf(key: string): string {
  const entry = (compiled as readonly { readonly key: string; readonly version: string }[]).find(
    (candidate) => candidate.key === key,
  );
  if (entry === undefined) {
    throw new Error(`defaultRecordView: ${key} is not compiled`);
  }
  return entry.version;
}

function node(
  id: string,
  type: string,
  props: Readonly<Record<string, unknown>>,
  slots: ViewDefinitionComponentNode['slots'] = {},
): ViewDefinitionComponentNode {
  return { kind: 'component', id, type, componentVersion: versionOf(type), props: { ...props }, slots, events: {} };
}

/**
 * The collection's stage or status field (R23): the first picklist whose options are marked
 * `stage`, else none. A collection says which field is its lifecycle; the page never guesses.
 */
export function stageFieldOf(schema: CollectionSchema): CollectionSchemaField | undefined {
  return schema.fields.find((field) => field.type === 'PICKLIST' && field.picklist?.stage === true);
}

/**
 * The key fields under the title (R23): the first six fields that are not an audit field, the
 * title, the stage field, write-only, or a long type; an empty one drops when the page draws.
 */
export function highlightFieldsOf(schema: CollectionSchema, stage?: CollectionSchemaField): readonly string[] {
  return schema.fields
    .filter(
      (field) =>
        !isAuditField(field) &&
        field.name !== schema.displayField &&
        field !== stage &&
        field.writeOnly !== true &&
        !LONG_TYPES.has(field.type),
    )
    .slice(0, MAX_HIGHLIGHTS)
    .map((field) => field.name);
}

/** A related list's source name: `related<n>`, in the definition's order. */
function sourceName(index: number): string {
  return `related${index}`;
}

/**
 * The default record page as a view definition (spec p2/34, kn-dev spec ops/ui-ledger R23): the
 * page a collection gets without a record page of its own, and the start of the page builder.
 *
 * - the header: the title with the stage field's badge and the key fields;
 * - the stage path, when the collection has a stage field;
 * - the Details tab (every other field: placed, or the detail's own list with `body: 'generated'`),
 *   then one tab per related list with its count; the record's History stays the last tab (the
 *   detail's own);
 * - the side column: one count per related list, the record's activity (collapsed, read once
 *   opened) and its record info (the audit fields).
 *
 * Every count is an `aggregate` source over the child collection, filtered on the record, so the
 * caller's own access decides it. Permissions are not applied here: the blocks apply them per caller.
 */
export interface DefaultRecordViewOptions {
  /**
   * `fields` (default, the page builder's start) places each field in the Details section, so an
   * author can arrange them. `generated` leaves the body slot empty: the detail draws its own field
   * list (`field-values`, inline edit, every readable field the view does not place elsewhere), as
   * the record page a collection gets with no view of its own does (kn-shell's default page).
   */
  readonly body?: 'fields' | 'generated';
}

export function defaultRecordView(schema: CollectionSchema, options: DefaultRecordViewOptions = {}): ViewDefinition {
  const stage = stageFieldOf(schema);
  const own = schema.fields.filter((field) => !isAuditField(field));
  const audit = schema.fields.filter((field) => isAuditField(field));
  const related = schema.relatedLists ?? [];
  const label = (entry: (typeof related)[number]) => entry.displayName ?? entry.collection;
  const count = (index: number) => ({ $source: sourceName(index), path: ['data', 'attributes', 'total'] });
  const header = [
    node('header', 'kn.record-header', {
      ...(stage === undefined ? {} : { statusField: stage.name }),
      highlightFields: highlightFieldsOf(schema, stage),
    }),
    ...(stage === undefined ? [] : [node('stage', 'kn.stage-path', { field: stage.name })]),
  ];
  const rail = [
    ...related.map((entry, index) =>
      node(`count-${index}`, 'kn.stat', { label: label(entry), value: count(index), format: { kind: 'integer' } }),
    ),
    // The record's activity, collapsed: its timeline reads only once opened, as the page's own
    // Activity panel does (#740).
    node(
      'activity',
      'kn.accordion',
      { label: { $message: 'blocks.detail.activity' } },
      {
        items: [
          node(
            'activity-item',
            'kn.accordion-item',
            { key: 'activity', title: { $message: 'blocks.detail.activity' } },
            { children: [node('activity-timeline', 'kn.timeline', { activity: true })] },
          ),
        ],
      },
    ),
    ...(audit.length === 0
      ? []
      : [
          node(
            'record-info',
            'kn.card',
            { title: { $message: 'blocks.detail.recordInfo' } },
            {
              children: [
                node(
                  'record-info-fields',
                  'kn.record-section',
                  { columns: 1 },
                  {
                    children: audit.map((field) =>
                      node(`field-${field.name}`, 'kn.record-field', { field: field.name }),
                    ),
                  },
                ),
              ],
            },
          ),
        ]),
  ];
  return {
    schemaVersion: 1,
    state: {},
    sources: Object.fromEntries(
      related.map((entry, index) => [
        sourceName(index),
        { kind: 'aggregate', collection: entry.collection, filter: { [entry.field]: { eq: { $route: 'id' } } } },
      ]),
    ),
    actions: {},
    nodes: [
      node(
        'record',
        'kn.record-detail',
        { collection: schema.name, id: { $route: 'id' } },
        {
          header,
          ...(options.body === 'generated'
            ? {}
            : {
                body: [
                  node(
                    'fields',
                    'kn.record-section',
                    {},
                    {
                      children: own.map((field) =>
                        node(`field-${field.name}`, 'kn.record-field', { field: field.name }),
                      ),
                    },
                  ),
                ],
              }),
          tabs: related.map((entry, index) =>
            node(
              `related-${index}`,
              'kn.record-section',
              { title: label(entry), columns: 1, count: count(index) },
              {
                children: [
                  node(`related-list-${index}`, 'kn.related-list', {
                    collection: entry.collection,
                    field: entry.field,
                    ...(entry.displayName === undefined ? {} : { title: entry.displayName }),
                  }),
                ],
              },
            ),
          ),
          rail,
        },
      ),
    ],
  };
}
