// The page drawer (spec p2/35 R8): the view's attributes, its typed state and its data sources.
// The server holds the limits: an entry past one comes back as a diagnostic.
import { type FormSchema, JsonSchemaForm } from '@kn/blocks';
import type { ViewDefinition } from '@kn/sdk';
import { Dialog, useT } from '@kn/ui';
import type { ReactNode } from 'react';
import { COLLECTIONS } from '../../api.ts';
import { useBuilder, useBuilderStore } from './context.tsx';

const PAGE_SCHEMA = (t: (key: string) => string): FormSchema => ({
  type: 'object',
  required: ['displayName'],
  properties: {
    displayName: { type: 'string', title: t('core.builder.displayName'), 'x-kn-order': 0 },
    description: { type: 'string', title: t('core.builder.description'), 'x-kn-widget': 'textarea', 'x-kn-order': 1 },
    requiredPermission: { type: 'string', title: t('core.builder.requiredPermission'), 'x-kn-order': 2 },
    // Kn-dev spec p8/10 R1: an app or portal view an agent may show by name.
    offeredToAgents: {
      type: 'boolean',
      title: t('core.builder.offeredToAgents'),
      description: t('core.builder.offeredToAgentsHelp'),
      'x-kn-order': 3,
    },
  },
});

const STATE_SCHEMA = (t: (key: string) => string): FormSchema => ({
  type: 'object',
  properties: {
    entries: {
      type: 'array',
      title: t('core.builder.state'),
      items: {
        type: 'object',
        properties: {
          name: { type: 'string', title: t('core.builder.entryName'), 'x-kn-order': 0 },
          type: { enum: ['string', 'boolean', 'integer'], title: t('core.builder.entryType'), 'x-kn-order': 1 },
          default: { title: t('core.builder.entryDefault'), 'x-kn-order': 2 },
        },
      },
    },
  },
});

/** A value that names a field of the entry's own collection (kn-dev spec p8/40 R2). */
const OF_COLLECTION = { 'x-kn-field': { of: { prop: 'collection' } } } as const;

const SOURCES_SCHEMA = (t: (key: string) => string): FormSchema => ({
  type: 'object',
  properties: {
    entries: {
      type: 'array',
      title: t('core.builder.sources'),
      items: {
        type: 'object',
        properties: {
          name: { type: 'string', title: t('core.builder.entryName'), 'x-kn-order': 0 },
          kind: { enum: ['query', 'record'], title: t('core.builder.sourceKind'), 'x-kn-order': 1 },
          collection: {
            type: 'string',
            title: t('core.builder.collection'),
            'x-kn-ref': { type: COLLECTIONS },
            'x-kn-order': 2,
          },
          select: {
            type: 'array',
            title: t('core.builder.fields'),
            uniqueItems: true,
            items: { type: 'string', ...OF_COLLECTION },
            'x-kn-order': 3,
          },
          id: { type: 'string', title: t('core.builder.recordId'), 'x-kn-order': 4 },
          filter: {
            type: 'object',
            title: t('core.builder.filter'),
            propertyNames: OF_COLLECTION,
            additionalProperties: { type: 'object' },
            'x-kn-order': 5,
          },
          sort: {
            type: 'array',
            title: t('core.builder.sort'),
            maxItems: 8,
            items: { type: 'string', ...OF_COLLECTION },
            'x-kn-widget': 'sort-keys',
            'x-kn-order': 6,
          },
          pageSize: { type: 'integer', title: t('core.builder.pageSize'), 'x-kn-order': 7 },
          activation: { enum: ['consumer', 'control'], title: t('core.builder.activation'), 'x-kn-order': 8 },
        },
      },
    },
  },
});

type Entry = Readonly<Record<string, unknown>>;

const stateEntries = (definition: ViewDefinition): readonly Entry[] =>
  Object.entries(definition.state).map(([name, entry]) => ({
    name,
    type: (entry.schema as { readonly type?: unknown }).type,
    default: entry.default,
  }));

/** A string needs `maxLength`, and an integer its bounds (view.v1's `stateSchema`). */
function stateSchemaOf(type: unknown): Entry {
  if (type === 'integer') {
    return { type, minimum: -9007199254740991, maximum: 9007199254740991 };
  }
  return type === 'boolean' ? { type } : { type: 'string', maxLength: 1000 };
}

const toState = (entries: readonly Entry[]): ViewDefinition['state'] =>
  Object.fromEntries(
    entries.map((entry) => [
      String(entry.name ?? ''),
      { schema: stateSchemaOf(entry.type), default: entry.default ?? null },
    ]),
  ) as ViewDefinition['state'];

const sourceEntries = (definition: ViewDefinition): readonly Entry[] =>
  Object.entries(definition.sources).map(([name, source]) => ({ name, ...source }));

const toSources = (entries: readonly Entry[]): ViewDefinition['sources'] =>
  Object.fromEntries(
    entries.map(({ name, ...source }) => [String(name ?? ''), { select: [], ...source }]),
  ) as unknown as ViewDefinition['sources'];

export function PageDrawer(): ReactNode {
  const t = useT();
  const store = useBuilderStore();
  const open = useBuilder((state) => state.panel === 'page');
  const view = useBuilder((state) => state.view);
  const { definition, displayName, description, requiredPermission, offeredToAgents } = view;
  const page = { displayName, description, requiredPermission, offeredToAgents };
  const pageValue = Object.fromEntries(Object.entries(page).filter(([, value]) => value !== null));
  return (
    <Dialog
      open={open}
      onOpenChange={(next) => store.setPanel(next ? 'page' : null)}
      title={t('core.builder.pageSettings')}
    >
      <div className="grid gap-4">
        <JsonSchemaForm
          schema={PAGE_SCHEMA(t)}
          idPrefix="builder-page"
          value={pageValue}
          onChange={(next) =>
            store.setPage({
              displayName: String(next.displayName ?? ''),
              description: typeof next.description === 'string' ? next.description : null,
              requiredPermission: typeof next.requiredPermission === 'string' ? next.requiredPermission : null,
              offeredToAgents: next.offeredToAgents === true,
            })
          }
        />
        <JsonSchemaForm
          schema={STATE_SCHEMA(t)}
          idPrefix="builder-state"
          value={{ entries: stateEntries(definition) }}
          onChange={(next) =>
            store.edit((old) => ({ ...old, state: toState((next.entries ?? []) as readonly Entry[]) }))
          }
        />
        <JsonSchemaForm
          schema={SOURCES_SCHEMA(t)}
          idPrefix="builder-sources"
          value={{ entries: sourceEntries(definition) }}
          onChange={(next) =>
            store.edit((old) => ({ ...old, sources: toSources((next.entries ?? []) as readonly Entry[]) }))
          }
        />
      </div>
    </Dialog>
  );
}
