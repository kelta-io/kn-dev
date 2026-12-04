import type { RenderModelRecordListDisplay, RenderModelRecordListError } from '@kn/protocol';
import type { CollectionSchema, CollectionSchemaField, JsonApiResource } from '@kn/sdk';
import { cn, ErrorMessage, useT } from '@kn/ui';
import { createContext, type ReactNode, useContext, useMemo, useState } from 'react';
import { RouteLink, type RouteNames, type RouteParams, useBlocks } from './context.tsx';
import type { ReferenceLabels } from './hooks.ts';
import type { FieldEditor } from './RecordForm.tsx';
import { RichTextView } from './RichTextView.tsx';
import type { RichTextDocument } from './richText.ts';

/** An item of "More actions" that a slot assignment adds: a route to open, nothing else. */
export interface RecordSlotAction {
  readonly key: string;
  readonly label: string;
  readonly icon?: string | undefined;
  /** The route it opens; without one (a component this build lacks) the item is disabled. */
  readonly route?: string | undefined;
  readonly params?: RouteParams | undefined;
}

/** A tab that a slot assignment adds after the page's own tabs. */
export interface RecordSlotTab {
  /** The `?tab=<name>` value. */
  readonly name: string;
  readonly label: string;
  readonly content: ReactNode;
}

/**
 * The record a page's record block shows, published to its page (kn-dev spec ops/ui-ledger R23):
 * host code beside the block (approval events, a record action's dialog) reads its state and
 * reloads it the way the block reads it, whether the standalone block or the core draws it.
 */
export interface RecordPageRecord {
  readonly collection: string;
  readonly record: JsonApiResource;
  readonly reload: () => void;
}

export interface RecordPageProviderProps {
  /** The sibling routes of the page's blocks, when a view names none. */
  readonly routes?: RouteNames | undefined;
  /** The route's record action keys, when a view names none. */
  readonly actions?: readonly string[] | undefined;
  /** `detail.actions` items, after the record actions. */
  readonly slotActions?: readonly RecordSlotAction[] | undefined;
  /** `detail.tab` items, after the view's own tabs. */
  readonly tabs?: readonly RecordSlotTab[] | undefined;
  /** The open tab (`?tab=`); without it the block keeps its own. */
  readonly tab?: string | undefined;
  readonly onTabChange?: ((name: string) => void) | undefined;
  /** `detail.rail` items, after the view's own rail. */
  readonly rail?: ReactNode;
  /** `list.toolbar` items. */
  readonly toolbar?: ReactNode;
  /** `form.section` items, after the form's fields. */
  readonly sections?: ReactNode;
  readonly children: ReactNode;
}

type RecordPageValue = Omit<RecordPageProviderProps, 'children'> & {
  /** The record the page's record block published, if any. */
  readonly current?: RecordPageRecord | null | undefined;
  /** A record block publishes its record here (and `null` when it goes). */
  readonly publish?: ((current: RecordPageRecord | null) => void) | undefined;
};

const NO_PAGE: RecordPageValue = {};
const RecordPage = createContext<RecordPageValue>(NO_PAGE);

/**
 * What a host route gives the record blocks under it (spec p2/34 R19–R21): its route names and
 * record actions, and the slot items of its area. A block reads them from here, whether the
 * shell's default page or an assigned view renders it.
 */
export function RecordPageProvider({
  routes,
  actions,
  slotActions,
  tabs,
  tab,
  onTabChange,
  rail,
  toolbar,
  sections,
  children,
}: RecordPageProviderProps): ReactNode {
  const [current, publish] = useState<RecordPageRecord | null>(null);
  const value = useMemo(
    () => ({ routes, actions, slotActions, tabs, tab, onTabChange, rail, toolbar, sections, current, publish }),
    [routes, actions, slotActions, tabs, tab, onTabChange, rail, toolbar, sections, current],
  );
  return <RecordPage.Provider value={value}>{children}</RecordPage.Provider>;
}

export function useRecordPage(): RecordPageValue {
  return useContext(RecordPage);
}

/** Below a record block: the routes stay, the slot items do not, so a slot's view cannot nest itself. */
export function RecordPageChildren({ children }: { readonly children: ReactNode }): ReactNode {
  const { routes } = useRecordPage();
  const value = useMemo(() => ({ routes }), [routes]);
  return <RecordPage.Provider value={value}>{children}</RecordPage.Provider>;
}

/** The record `kn.record-detail` read, for the blocks in its slots (spec p2/34 R4): no second read. */
export interface RecordContextValue {
  readonly collection: string;
  readonly schema: CollectionSchema;
  readonly record: JsonApiResource;
  readonly etag: string | null;
  readonly reload: () => Promise<void>;
  readonly canEdit: boolean;
  /** Every field the caller may see. */
  readonly fields: readonly CollectionSchemaField[];
  readonly references: ReferenceLabels;
  readonly routes: Partial<RouteNames>;
}

export const RecordContext = createContext<RecordContextValue | null>(null);

/** What `kn.record-form` gives the controls in its slots (spec p2/34 R11). */
export interface RecordFormContextValue {
  readonly schema: CollectionSchema;
  /** Every field the caller may see. */
  readonly visible: readonly CollectionSchemaField[];
  /** The fields the caller may change here. */
  readonly editable: readonly CollectionSchemaField[];
  /** The record being edited; null on create. */
  readonly record: JsonApiResource | null;
  readonly references: ReferenceLabels;
  /**
   * The control of an editable field; `field` may carry a view's label, help or `required`, and
   * `editor` replaces the control (a view block that edits one field, kn-dev spec p5/05 C14).
   */
  readonly control: (field: CollectionSchemaField, editor?: FieldEditor) => ReactNode;
}

export const RecordFormContext = createContext<RecordFormContextValue | null>(null);

/** The enclosing `kn.record-form`'s fields and controls; null outside one (a view block's read). */
export function useRecordForm(): RecordFormContextValue | null {
  return useContext(RecordFormContext);
}

/** One of the view's own tabs: each `kn.record-section` of `kn.record-detail`'s `tabs` slot. */
export interface SectionTab {
  readonly name: string;
  readonly label: string;
  /** A count beside the label, zero included (kn-dev spec ops/ui-ledger R13). */
  readonly count?: number | undefined;
}

/** Takes a section as a tab; returns its removal. Null outside the `tabs` slot. */
export type SectionTabRegister = (tab: SectionTab) => () => void;

export const SectionTabs = createContext<SectionTabRegister | null>(null);

/** Literal classes: Tailwind reads these from the source. */
const SECTION_GRID: Readonly<Record<number, string>> = {
  1: 'grid grid-cols-1 gap-3',
  2: 'grid grid-cols-1 gap-3 sm:grid-cols-2',
  3: 'grid grid-cols-1 gap-3 sm:grid-cols-2 lg:grid-cols-3',
  4: 'grid grid-cols-1 gap-3 sm:grid-cols-2 lg:grid-cols-4',
};

const SPAN: Readonly<Record<number, string>> = {
  1: '',
  2: 'sm:col-span-2',
  3: 'sm:col-span-2 lg:col-span-3',
  4: 'sm:col-span-2 lg:col-span-4',
};

export function sectionGrid(columns: number): string {
  return SECTION_GRID[columns] ?? SECTION_GRID[2] ?? '';
}

export function spanClass(span: number | undefined): string {
  return SPAN[span ?? 1] ?? '';
}

// ---- the shared core's models, drawn (kn-dev spec p2/46 R25, R27): presentational only ----

/**
 * One value as the core's model gives it (`render-models/kn.record-list.v1#/$defs/display`): its
 * text, and the link, href, rich text or diagnostic the core decided. `linked` false draws a link
 * as text (inside a button or another link).
 */
export function ModelValue({
  value,
  linked = true,
  testId,
  className,
}: {
  readonly value: RenderModelRecordListDisplay;
  readonly linked?: boolean | undefined;
  readonly testId?: string | undefined;
  readonly className?: string | undefined;
}): ReactNode {
  if (value.error !== undefined) {
    return (
      <span data-testid={testId} className={cn('inline-flex flex-col', className)}>
        <span>{value.text}</span>
        <span role="status" className="block whitespace-normal text-danger">
          {value.error}
        </span>
      </span>
    );
  }
  if (value.unavailable !== undefined) {
    return (
      <span data-testid={testId} title={value.unavailable} className={cn('text-muted-fg', className)}>
        <span aria-hidden="true">{value.text}</span>
        <span className="sr-only">{value.unavailable}</span>
      </span>
    );
  }
  if (value.link !== undefined && linked) {
    return (
      <RouteLink
        route={value.link.route}
        params={value.link.params}
        testId={testId}
        className={cn('text-primary underline-offset-4 hover:underline', className)}
      >
        {value.text}
      </RouteLink>
    );
  }
  if (value.href !== undefined && linked) {
    const external = /^(https?|ftp):/i.test(value.href);
    return (
      <a
        data-testid={testId}
        href={value.href}
        {...(external ? { target: '_blank', rel: 'noopener noreferrer' } : {})}
        className={cn('break-all text-primary underline-offset-4 hover:underline', className)}
      >
        {value.text}
      </a>
    );
  }
  if (value.richText !== undefined) {
    return (
      <RichTextView
        document={value.richText as unknown as RichTextDocument}
        links={linked}
        testId={testId}
        className={className}
      />
    );
  }
  if (value.code === true) {
    return (
      <pre data-testid={testId} className={cn('m-0 whitespace-pre-wrap font-mono text-xs', className)}>
        {value.text}
      </pre>
    );
  }
  return (
    <span data-testid={testId} className={cn(value.multiline === true && 'whitespace-pre-line', className)}>
      {value.text}
    </span>
  );
}

/** A failed read in a model (`$defs/error`), as `BlockError` draws a thrown one. */
export function ModelError({
  error,
  what,
  onRetry,
}: {
  readonly error: RenderModelRecordListError | undefined;
  readonly what: 'record' | 'collection';
  readonly onRetry: () => void;
}): ReactNode {
  const t = useT();
  const { fallbacks } = useBlocks();
  const status = error?.status ?? null;
  if (status === 403) {
    return <fallbacks.Forbidden />;
  }
  if (status === 404) {
    return <fallbacks.NotFound what={what} />;
  }
  const busy = status === 429 || status === 503;
  return (
    <ErrorMessage
      title={busy ? t('blocks.error.busy') : t('blocks.error.title')}
      detail={busy ? null : (error?.detail ?? null)}
      requestId={error?.requestId ?? null}
      onRetry={onRetry}
    />
  );
}
