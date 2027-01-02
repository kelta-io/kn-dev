// Preview (spec p2/35 R15, Q1): the shared core over the draft (a `definition` target, kn-dev spec
// p2/46 R37), as the signed-in author. Inert actions come from the core's preview mode, so there is
// no second renderer. It never goes
// through `shell.view`, and nothing renders to any other user. A record page asks for a record to
// show (R16), from the first records the author may read, and binds its id as the route's. The
// stage is never blank (R26): a route value or a record the author has not given stays missing, as
// the runtime treats it, and the page draws; what the author gives is kept for the tab (R27).
import { type BlocksEditing, displayValue, type FieldSample, useBlocks } from '@kn/blocks';
import { CoreView } from '@kn/blocks/view-runtime';
import { type ApiClient, type CollectionSchema, records } from '@kn/sdk';
import { useApi } from '@kn/sdk/react';
import { useWorkspace } from '@kn/shell-api';
import { ViewBlocks } from '@kn/shell-api/setup';
import { cn, EmptyState, Input, NativeSelect, Skeleton, toast, useT } from '@kn/ui';
import { useQuery } from '@tanstack/react-query';
import { type ReactNode, useCallback, useEffect, useId, useMemo, useRef, useState } from 'react';
import { useBuilder, useBuilderStore } from './context.tsx';
import { locate } from './model.ts';
import { DETAIL_PAGE } from './recordPage.ts';
import { StageOverlay } from './StageOverlay.tsx';
import type { MessageCatalog } from './store.ts';

type Messages = Readonly<Record<string, string | Readonly<Record<string, string>>>>;

/** The draft's `$message` copy: the catalog with the author's unsaved copy over it. */
function draftMessages(catalog: MessageCatalog | null, copy: Readonly<Record<string, string>>): Messages {
  const messages: Record<string, string | Readonly<Record<string, string>>> = { ...catalog?.messages };
  for (const [key, text] of Object.entries(copy)) {
    const old = messages[key];
    messages[key] = typeof old === 'object' ? { ...old, other: text } : text;
  }
  return messages;
}

/** The sample route values and the previewed record of one view, kept among the tab's drafts, which sign-out clears (R27). */
interface Kept {
  readonly samples: Readonly<Record<string, string>>;
  readonly record: string;
}

type Drafts = BlocksEditing['drafts'];

const keptKey = (view: string): string => `builder-samples:${view}`;

function readKept(drafts: Drafts, view: string): Kept {
  try {
    const value: unknown = JSON.parse(drafts?.getItem(keptKey(view)) ?? 'null');
    if (typeof value === 'object' && value !== null) {
      const { samples, record } = value as { samples?: unknown; record?: unknown };
      const named = Object.entries(typeof samples === 'object' && samples !== null ? samples : {}).filter(
        (entry): entry is [string, string] => typeof entry[1] === 'string',
      );
      return { samples: Object.fromEntries(named), record: typeof record === 'string' ? record : '' };
    }
  } catch {
    // A storage that is off or holds something else keeps nothing.
  }
  return { samples: {}, record: '' };
}

function writeKept(drafts: Drafts, view: string, kept: Kept): void {
  try {
    drafts?.setItem(keptKey(view), JSON.stringify(kept));
  } catch {
    // A storage that refuses writes keeps nothing; the stage still draws.
  }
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
    record: record as FieldSample['record'],
    id: record.id,
    label: schema === null ? record.id : displayValue(record as Parameters<typeof displayValue>[0], schema),
  }));
}

/** A record a record page can preview. */
interface Choice {
  readonly record: FieldSample['record'];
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

/** The route values the author has given, and the record's id when one is chosen (R26). */
function given(samples: Readonly<Record<string, string>>, record: string): Record<string, string> {
  const filled = Object.entries(samples).filter(([, value]) => value.trim() !== '');
  return { ...Object.fromEntries(filled), ...(record === '' ? {} : { id: record }) };
}

export function Preview({ designing = false }: { readonly designing?: boolean } = {}): ReactNode {
  const store = useBuilderStore();
  const surface = useRef<HTMLDivElement>(null);
  const selected = useBuilder((state) => state.selected);
  const t = useT();
  const api = useApi();
  const workspace = useWorkspace();
  const drafts = useBlocks().editing?.drafts ?? null;
  const [width, setWidth] = useState<Width>('desktop');
  const collection = useBuilder((state) => state.recordCollection);
  const recordSlot = useBuilder((state) => state.recordKind?.slot);
  const definition = useBuilder((state) => state.view.definition);
  const row = useBuilder((state) => state.row);
  const viewName = row?.name ?? '';
  const [kept, setKept] = useState<{ readonly view: string; readonly value: Kept } | null>(null);
  const current = kept?.view === viewName ? kept.value : readKept(drafts, viewName);
  const { samples, record } = current;
  const keep = useCallback(
    (value: Kept) => {
      writeKept(drafts, viewName, value);
      setKept({ view: viewName, value });
    },
    [drafts, viewName],
  );
  const setSamples = (next: Record<string, string>) => keep({ samples: next, record });
  const setRecord = useCallback((id: string) => keep({ samples, record: id }), [keep, samples]);
  const sampleId = useId();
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
  const shown = choices.data?.find((choice) => choice.id === record)?.record;
  useEffect(() => {
    store.setPreviewRecord(collection === null || shown === undefined ? null : { collection, record: shown });
  }, [store, collection, shown]);
  const catalog = useBuilder((state) => state.messages);
  const copy = useBuilder((state) => state.view.copy);
  const messages = useMemo(() => draftMessages(catalog, copy), [catalog, copy]);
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
  const onInert = useCallback(() => toast(t('blocks.view.previewInert'), 'neutral'), [t]);
  // A new draft is a new session, as a new content hash is for a stored view.
  const revision = useRef({ definition, messages, count: 0 });
  if (revision.current.definition !== definition || revision.current.messages !== messages) {
    revision.current = { definition, messages, count: revision.current.count + 1 };
  }
  if (row === null) {
    return <Skeleton />;
  }
  const area = row.area === 'setup' ? 'setup' : 'app';
  const routeValues = given(samples, collection === null ? '' : record);
  // A record page opens once its record is chosen: opened before that, it has no id to read. With no
  // record to choose, a page that is only its record says so; one that holds more still draws, and
  // so does a form, which adds a record when it has no id.
  const unchosen = collection !== null && record === '';
  const waiting = unchosen && !choices.isError && choices.data?.length !== 0;
  const noRecord = unchosen && !waiting && recordSlot === DETAIL_PAGE && definition.nodes.length === 1;
  return (
    <section
      data-testid="builder-stage"
      aria-label={t('core.builder.previewRegion')}
      className="layout-stage grid gap-2"
    >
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
        {collection === null || noRecord ? null : (
          <RecordChoice choices={choices.data} value={record} onChange={setRecord} />
        )}
      </div>
      <div
        ref={surface}
        data-designing={designing}
        className={cn('layout-record relative w-full', WIDTHS[width])}
        onClickCapture={(event) => {
          if (!designing || !(event.target instanceof Element)) return;
          // The overlay is in the surface too: its toolbar and its text field take their own clicks.
          if (event.target.closest('[data-testid="builder-stage-overlay"]') !== null) return;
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
        {waiting ? (
          <Skeleton className="h-48 w-full" />
        ) : noRecord ? (
          <EmptyState title={t('core.builder.previewNoRecord')} />
        ) : (
          <ViewBlocks area={area}>
            {(registry) => (
              <CoreView
                // The session reads its target once, so new route values open a new one too.
                key={`${revision.current.count}:${JSON.stringify(routeValues)}`}
                target={{
                  definition: definition as unknown as Readonly<Record<string, unknown>>,
                  name: row.name,
                  area,
                  params: routeValues,
                  messages,
                }}
                options={{ area, preview: true, page: true }}
                registry={registry}
                onInert={onInert}
              />
            )}
          </ViewBlocks>
        )}
        {designing && <StageOverlay surface={surface} />}
      </div>
    </section>
  );
}
