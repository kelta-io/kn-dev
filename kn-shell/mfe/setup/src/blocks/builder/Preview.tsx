// Preview (spec p2/35 R15, Q1): the real runtime over the draft, as the signed-in author. Inert
// actions come from the runtime's own preview mode, so there is no second renderer. It never goes
// through `shell.view`, and nothing renders to any other user. A record page asks for a record to
// show (R16), from the first records the author may read, and binds its id as the route's.
import { displayValue } from '@kn/blocks';
import { type AdmittedView, readView, type ViewPreview, ViewRuntime } from '@kn/blocks/view-runtime';
import { type ApiClient, type CollectionSchema, records } from '@kn/sdk';
import { useApi } from '@kn/sdk/react';
import { useRouteTable, useWorkspace } from '@kn/shell-api';
import { ViewBlocks } from '@kn/shell-api/setup';
import { cn, createTranslate, Input, NativeSelect, Skeleton, toast, useT } from '@kn/ui';
import { useQuery } from '@tanstack/react-query';
import { type ReactNode, useEffect, useId, useMemo, useRef, useState } from 'react';
import { useBuilder, useBuilderStore } from './context.tsx';
import { locate } from './model.ts';
import type { MessageCatalog } from './store.ts';

type MessageOf = (key: string, values: Readonly<Record<string, unknown>>) => string | undefined;

/** `$message` text for the runtime: the catalog with the author's unsaved copy over it. */
function messageOf(catalog: MessageCatalog | null, copy: Readonly<Record<string, string>>): MessageOf {
  const messages = { ...catalog?.messages };
  for (const [key, text] of Object.entries(copy)) {
    const old = messages[key];
    messages[key] = typeof old === 'object' ? { ...old, other: text } : text;
  }
  const translate = createTranslate(messages, catalog?.locale ?? 'en');
  return (key, values) =>
    Object.hasOwn(messages, key)
      ? translate(
          key,
          Object.fromEntries(
            Object.entries(values).map(([name, value]) => [name, typeof value === 'number' ? value : String(value)]),
          ),
        )
      : undefined;
}

const WIDTHS = { phone: 'max-w-sm', tablet: 'max-w-3xl', desktop: 'max-w-none' } as const;
type Width = keyof typeof WIDTHS;

const WIDTH_KEYS = {
  phone: 'core.builder.width.phone',
  tablet: 'core.builder.width.tablet',
  desktop: 'core.builder.width.desktop',
} as const;

/** How many records the preview offers to show. */
const RECORD_CHOICES = 25;

async function recordChoices(api: ApiClient, collection: string, schema: CollectionSchema | null, signal: AbortSignal) {
  const found = await records(api, collection).list({ page: { number: 1, size: RECORD_CHOICES } }, { signal });
  return found.data.map((record) => ({
    id: record.id,
    label: schema === null ? record.id : displayValue(record as Parameters<typeof displayValue>[0], schema),
  }));
}

/** A record a record page can preview. */
interface Choice {
  readonly id: string;
  readonly label: string;
}

/** The record a record page previews: the first one the author may read, until they pick another. */
function RecordChoice({
  choices,
  value,
  onChange,
}: {
  readonly choices: readonly Choice[] | undefined;
  readonly value: string;
  readonly onChange: (id: string) => void;
}): ReactNode {
  const t = useT();
  const first = choices?.[0]?.id;
  useEffect(() => {
    if (value === '' && first !== undefined) {
      onChange(first);
    }
  }, [value, first, onChange]);
  if (choices !== undefined && choices.length === 0) {
    return <p className="text-sm text-muted-foreground">{t('core.builder.previewNoRecord')}</p>;
  }
  return (
    <NativeSelect
      aria-label={t('core.builder.previewRecord')}
      value={value}
      onChange={(event) => onChange(event.target.value)}
    >
      {(choices ?? []).map((choice) => (
        <option key={choice.id} value={choice.id}>
          {choice.label}
        </option>
      ))}
    </NativeSelect>
  );
}

/** Route-bound Setup pages need the same sample parameters in either editor mode. */
function routeBindings(value: unknown, names = new Set<string>()): Set<string> {
  if (value === null || typeof value !== 'object') return names;
  if ('$route' in value && typeof value.$route === 'string') names.add(value.$route);
  for (const child of Object.values(value)) routeBindings(child, names);
  return names;
}

/** Selecting a rendered column or filter takes the author to its label in the inspector. */
function focusListLabel(target: Element, id: string, props: Readonly<Record<string, unknown>>): void {
  const control = target.closest('label')?.control ?? target;
  const part = control.closest('[data-testid^="header-"],[data-testid^="filter-"]')?.getAttribute('data-testid');
  if (!part) return;
  const header = part.startsWith('header-');
  const property = header ? 'columnLayout' : 'filters';
  const items = props[property];
  if (!Array.isArray(items)) return;
  const field = part.slice(part.indexOf('-') + 1);
  const index = items.findIndex((item) => item?.field === field);
  if (index < 0) return;
  // Selection mounts the inspector at the end of this event.
  requestAnimationFrame(() => document.getElementById(`builder-prop-${id}-${property}-${index}-label`)?.focus());
}

export function Preview({ designing = false }: { readonly designing?: boolean } = {}): ReactNode {
  const store = useBuilderStore();
  const surface = useRef<HTMLDivElement>(null);
  const selected = useBuilder((state) => state.selected);
  const t = useT();
  const api = useApi();
  const table = useRouteTable();
  const workspace = useWorkspace();
  const [width, setWidth] = useState<Width>('desktop');
  const [record, setRecord] = useState('');
  const collection = useBuilder((state) => state.recordCollection);
  const definition = useBuilder((state) => state.history.present);
  const row = useBuilder((state) => state.row);
  const sampleId = useId();
  const [samples, setSamples] = useState<Record<string, string>>({});
  const params = useMemo(
    () =>
      row?.area === 'setup'
        ? [...routeBindings(definition)].filter((name) => name !== 'id' || collection === null)
        : [],
    [row?.area, definition, collection],
  );
  const schema = useBuilder((state) => state.schema);
  const choices = useQuery({
    queryKey: ['builder-preview-records', workspace.slug, collection, schema === null],
    queryFn: ({ signal }) => recordChoices(api, collection ?? '', schema, signal),
    enabled: collection !== null,
  });
  const noRecord = choices.data !== undefined && choices.data.length === 0;
  const catalog = useBuilder((state) => state.messages);
  const copy = useBuilder((state) => state.copy);
  const message = useMemo(() => messageOf(catalog, copy), [catalog, copy]);
  // The tenant's effective limits come with a render; the builder's own view has one.
  const own = (table.current?.target as { readonly ref?: string } | null)?.ref ?? '';
  const limits = useQuery({
    queryKey: ['builder-view-limits', own],
    queryFn: async ({ signal }) => {
      const read = await readView(api, own, { signal });
      if (read.kind !== 'view') {
        throw new Error('the builder cannot read its own view');
      }
      return read.view.limits;
    },
  });
  useEffect(() => {
    const root = surface.current;
    if (!designing || selected === null || root === null) return;
    const mark = () => {
      const node = root.querySelector(`[data-testid="view-node-${CSS.escape(selected)}"]`);
      node?.setAttribute('data-layout-selected', '');
    };
    mark();
    const observer = new MutationObserver(mark);
    observer.observe(root, { childList: true, subtree: true });
    return () => {
      observer.disconnect();
      root.querySelector('[data-layout-selected]')?.removeAttribute('data-layout-selected');
    };
  }, [selected, designing]);
  // Spec p2/35 R4: a stage that cannot draw (a route sample missing, or no record to show) opens
  // the outline, so the draft's node tree is in view.
  const missing = !params.every((name) => samples[name]?.trim()) || (collection !== null && noRecord);
  useEffect(() => {
    store.setStageBlank(designing && missing);
  }, [store, designing, missing]);
  useEffect(() => () => store.setStageBlank(false), [store]);
  const preview = useMemo<ViewPreview>(() => ({ onInert: () => toast(t('blocks.view.previewInert'), 'neutral') }), [t]);
  // A new draft is a new runtime, as a new content hash is for a stored view.
  const revision = useRef({ definition, count: 0 });
  if (revision.current.definition !== definition) {
    revision.current = { definition, count: revision.current.count + 1 };
  }
  if (limits.data === undefined || row === null) {
    return <Skeleton />;
  }
  const view: AdmittedView = {
    name: row.name,
    area: row.area,
    contentHash: revision.current.count.toString(16).padStart(64, '0'),
    definition,
    limits: limits.data,
    subjectId: '',
    tenantId: '',
  };
  return (
    <section aria-label={t('core.builder.previewRegion')} className="layout-stage grid gap-2">
      <div className="layout-stage-tools">
        <p className="text-sm text-muted-foreground">{t('core.builder.previewNote')}</p>
        <NativeSelect
          aria-label={t('core.builder.deviceWidth')}
          value={width}
          onChange={(event) => setWidth(event.target.value as Width)}
        >
          {(Object.keys(WIDTHS) as Width[]).map((name) => (
            <option key={name} value={name}>
              {t(WIDTH_KEYS[name])}
            </option>
          ))}
        </NativeSelect>
        {params.map((name) => (
          <label htmlFor={`${sampleId}-${name}`} className="grid gap-1 text-xs" key={name}>
            {name}
            <Input
              id={`${sampleId}-${name}`}
              value={samples[name] ?? ''}
              onChange={(event) => setSamples({ ...samples, [name]: event.target.value })}
            />
          </label>
        ))}
        {collection === null ? null : <RecordChoice choices={choices.data} value={record} onChange={setRecord} />}
      </div>
      <div
        ref={surface}
        data-designing={designing}
        className={cn('layout-record w-full rounded border border-border p-2', WIDTHS[width])}
        onClickCapture={(event) => {
          if (!designing || !(event.target instanceof Element)) return;
          event.preventDefault();
          event.stopPropagation();
          const element = event.target.closest('[data-testid^="view-node-"]');
          const id = element?.getAttribute('data-testid')?.slice('view-node-'.length);
          if (!id) return;
          const node = locate(definition, id)?.node;
          if (!node) return;
          store.select(id);
          if (node.kind === 'component' && node.type === 'kn.record-list') focusListLabel(event.target, id, node.props);
        }}
      >
        {/* The shell resolves the draft's module keys and module record actions, as on the page
            (kn-dev spec p4/08 C10). */}
        {params.every((name) => samples[name]?.trim()) && (collection === null || record !== '') && (
          <ViewBlocks view={view}>
            {(registry) => (
              <ViewRuntime
                view={view}
                routeParams={collection === null ? samples : { ...samples, id: record }}
                principalKey={`preview:${workspace.slug}`}
                setupRoute={row.area === 'setup'}
                preview={preview}
                message={message}
                registry={registry}
              />
            )}
          </ViewBlocks>
        )}
      </div>
    </section>
  );
}
