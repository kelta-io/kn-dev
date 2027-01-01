import type { RenderModelRecordDetail } from '@kn/protocol';
import {
  type CollectionSchema,
  type CollectionSchemaField,
  classifyError,
  fieldErrors,
  fieldValue,
  isApiError,
  type JsonApiResource,
  recordWrite,
} from '@kn/sdk';
import { useCollectionDefinition, useDeleteRecord, useRecord, useUpdateRecord } from '@kn/sdk/react';
import {
  AlertDialog,
  Badge,
  Button,
  cn,
  ErrorMessage,
  Icon,
  Menu,
  type MenuItem,
  Page,
  PageHeader,
  Skeleton,
  TabList,
  TabsPanel,
  toast,
  useT,
  VisuallyHidden,
} from '@kn/ui';
import {
  type KeyboardEvent,
  lazy,
  type ReactNode,
  Suspense,
  useCallback,
  useContext,
  useEffect,
  useId,
  useMemo,
  useRef,
  useState,
} from 'react';
import { approvalState } from './approval.ts';
import { BlockError } from './BlockError.tsx';
import { ConfirmDialog } from './ConfirmDialog.tsx';
import { type RecordAction, RouteLink, type RouteNames, useBlocks } from './context.tsx';
import { ActionButtons, dataMenuItem, isDataAction } from './DataActions.tsx';
import { FavoriteToggle } from './FavoriteToggle.tsx';
import { FieldControl } from './FieldControl.tsx';
import { FieldValue } from './FieldValue.tsx';
import {
  type ControlValue,
  companionValues,
  displayValue,
  fieldLabel,
  fromControlValue,
  isEditable,
  objectPermission,
  readableFields,
  toControlValue,
} from './fields.ts';
import {
  includeRefused,
  type ReferenceLabels,
  referenceOf,
  useCurrencies,
  useReferenceLabels,
  useRenderers,
} from './hooks.ts';
import { RecordConflictDialog } from './RecordConflictDialog.tsx';
import { InlineFieldView } from './RecordField.tsx';
import { RecordHistory, RecordHistoryPanel } from './RecordHistory.tsx';
import { RelatedList, RelatedListView } from './RelatedList.tsx';
import {
  ModelError,
  RecordContext,
  type RecordContextValue,
  RecordPageChildren,
  RecordPageCurrent,
  type RecordSlotTab,
  type SectionTab,
  type SectionTabRegister,
  SectionTabs,
  useRecordPage,
} from './record-page.tsx';
import { RecordVersion, type RecordVersionSelection } from './record-version.ts';
import type { ViewComponentProps } from './view-runtime/registry.tsx';
import { ChildNodeContext } from './view-runtime/runtime.ts';

export interface RecordDetailProps {
  readonly collection: string;
  readonly id: string;
  /** The sibling routes; default the host route's (`RecordPageProvider`). */
  readonly routes?: RouteNames | undefined;
  /** Registry keys of record actions shown in "More actions" (finding 19). */
  readonly actions?: readonly string[] | undefined;
  /** The shell reads it: a route asking for its slot assignments (spec p2/34 R19). */
  readonly slots?: boolean | undefined;
  /** Replaces the title; Edit and More actions stay beside it. */
  readonly header?: ReactNode;
  /** Replaces the field list and the related lists. */
  readonly body?: ReactNode;
  /** Each `kn.record-section` in it is a tab after the body's. */
  readonly tabs?: ReactNode;
  /** A column beside the body, shown only when something in it shows. */
  readonly rail?: ReactNode;
  /** Drawn in the main column below the sections and tabs (kn-dev spec p8/25 R25). */
  readonly footer?: ReactNode;
}

/**
 * One record (spec p1/11 → Record detail): its display value as the `h1`, every field the caller
 * may see (`field-values`, audit fields last), inline edit (`inline-field-<name>`: Enter or blur
 * saves one field with `If-Match`, Escape cancels), Edit (`edit-button`) and "More actions" with
 * Delete (`delete-button`) and the route's record actions, then one related list per
 * `relatedLists` entry (`related-list`). The slots arrange the page (spec p2/34 R4): each is the
 * default while empty, and the blocks in them read this block's record, never their own.
 *
 * A record with a pending approval (`meta.approval.pending`, kn-dev spec p3/12 C3) shows the badge
 * `record-approval-badge`, with a lock icon when `locked.update`. A lock on update hides Edit and
 * turns inline editing off; a lock on delete leaves Delete out of the menu. The server enforces
 * both (`409 RECORD_LOCKED`); the page only stops offering them.
 */
export function RecordDetail({
  collection,
  id,
  routes,
  actions,
  header,
  body,
  tabs,
  rail,
  footer,
}: RecordDetailProps): ReactNode {
  const t = useT();
  const page = useRecordPage();
  const { schema, record, include, renderers } = useDetailRecord(collection, id);
  if (schema.isError || record.isError) {
    return (
      <Page testId="record-detail" className="kn-record-detail">
        {schema.isError ? (
          <BlockError error={schema.error} onRetry={() => void schema.refetch()} what="collection" />
        ) : (
          <BlockError error={record.error} onRetry={() => void record.refetch()} what="record" />
        )}
      </Page>
    );
  }
  if (schema.data === undefined || record.data === undefined || !renderers.ready) {
    return (
      <Page testId="record-detail" className="kn-record-detail" aria-busy="true">
        <VisuallyHidden>{t('blocks.detail.loading')}</VisuallyHidden>
        <Skeleton className="h-8 w-64" />
        <Skeleton className="h-48 w-full" />
      </Page>
    );
  }
  return (
    <RecordDetailBody
      collection={collection}
      routes={routes ?? page.routes ?? NO_ROUTES}
      actions={actions ?? page.actions ?? NO_ACTIONS}
      header={header}
      body={body}
      tabs={tabs}
      rail={rail}
      footer={footer}
      schema={schema.data}
      record={record.data.record}
      includePaths={include}
      included={record.data.included}
      etag={record.data.etag}
      reload={async () => {
        await record.refetch();
      }}
    />
  );
}

export interface DetailRecordOptions {
  /**
   * Only read what another block of the page already asked for, never fetch: the route's approval
   * events take the record from the page's own query. Under an assigned view the core reads the
   * record, so a fetch here would read the definition, the field types and the record a second time.
   */
  readonly observe?: boolean;
}

/** The record a detail page shows, with its definition and include paths (shared with `RecordForm` and the route's approval events). */
export function useDetailRecord(collection: string, id: string | undefined, options: DetailRecordOptions = {}) {
  const fetch = options.observe !== true;
  const schema = useCollectionDefinition(collection, { enabled: fetch });
  const renderers = useRenderers({ enabled: fetch });
  const { permissions } = useBlocks();
  const include = useMemo(
    () =>
      schema.data
        ? readableFields(schema.data, permissions)
            .filter((field) => field.reference?.target && objectPermission(permissions, field.reference.target).canRead)
            .map((field) => field.name)
            .slice(0, 10)
        : [],
    [schema.data, permissions],
  );
  const compound = useRecord(collection, id ?? '', {
    include,
    enabled: fetch && id !== undefined && include.length > 0,
    staleTime: 1000,
  });
  // A tenant can limit include paths or restrict individual targets. The primary record remains usable.
  const refused = includeRefused(compound.error);
  const plain = useRecord(collection, id ?? '', {
    enabled: fetch && id !== undefined && !!schema.data && (!include.length || refused),
    staleTime: 1000,
  });
  const record = include.length && !refused ? compound : plain;
  return { schema, record, include, renderers };
}

const ActivityPanel = lazy(async () => ({ default: (await import('./RecordActivity.tsx')).RecordActivity }));
const ActivityPanelOf = lazy(async () => ({ default: (await import('./RecordActivity.tsx')).RecordActivityPanel }));

const NO_ROUTES: Partial<RouteNames> = {};
const NO_ACTIONS: readonly string[] = [];
const NO_TABS: readonly RecordSlotTab[] = [];
const DETAILS_TAB = 'details';
const HISTORY_TAB = 'history';

/** `?version=N` of the page, when it names a version (spec p2/30 R20). */
function versionParam(raw: string | null | undefined): number | null {
  const version = Number(raw ?? '');
  return Number.isInteger(version) && version > 0 ? version : null;
}

interface BodyProps extends Pick<RecordDetailProps, 'header' | 'body' | 'tabs' | 'rail' | 'footer'> {
  readonly collection: string;
  readonly routes: Partial<RouteNames>;
  readonly actions: readonly string[];
  readonly schema: CollectionSchema;
  readonly record: JsonApiResource;
  readonly includePaths: readonly string[];
  readonly included?: readonly JsonApiResource[] | undefined;
  readonly etag: string | null;
  readonly reload: () => Promise<void>;
}

function RecordDetailBody({
  collection,
  routes,
  actions,
  header,
  body,
  tabs,
  rail,
  footer,
  schema,
  record,
  included,
  includePaths,
  etag,
  reload,
}: BodyProps): ReactNode {
  const t = useT();
  const page = useRecordPage();
  const { navigation, permissions, recordActions } = useBlocks();
  const allowed = objectPermission(permissions, collection);
  const fields = useMemo(() => readableFields(schema, permissions), [schema, permissions]);
  const records = useMemo(() => [record], [record]);
  const references = useReferenceLabels(fields, records, included, includePaths);
  const remove = useDeleteRecord(collection);
  const [showActivity, setShowActivity] = useState(false);
  const [confirming, setConfirming] = useState(false);
  const [openAction, setOpenAction] = useState<RecordAction | null>(null);
  const [version, setVersion] = useState(() => versionParam(navigation.query?.('version')));
  const [openedTab, setOpenedTab] = useState<string | undefined>(undefined);
  const { onTabChange, publish } = page;
  const reloadRef = useRef(reload);
  reloadRef.current = reload;
  // The record, published to the page for host code beside the block (ui-ledger R23).
  useEffect(() => {
    if (publish === undefined) return;
    publish({ collection, record, reload: () => void reloadRef.current() });
    return () => publish(null);
  }, [publish, collection, record]);
  const selection = useMemo<RecordVersionSelection>(
    () => ({
      version,
      open: (number) => {
        setVersion(number);
        setOpenedTab(HISTORY_TAB);
        onTabChange?.(HISTORY_TAB);
      },
      back: () => setVersion(null),
    }),
    [version, onTabChange],
  );
  const pending = approvalState(record)?.pending ?? null;
  const canEdit = !schema.readOnly && allowed.canEdit && pending?.locked.update !== true;
  const editRoute = routes.edit;
  const listRoute = routes.list;
  const canDelete = !schema.readOnly && allowed.canDelete && listRoute !== undefined && pending?.locked.delete !== true;

  const menu: MenuItem[] = [
    ...(canDelete
      ? [
          {
            key: 'delete',
            label: t('blocks.detail.delete'),
            icon: 'trash',
            tone: 'danger' as const,
            testId: 'delete-button',
            onSelect: () => setConfirming(true),
          },
        ]
      : []),
    ...actions.flatMap((key): MenuItem[] => {
      const action = recordActions[key];
      if (action === undefined || action.visible?.({ collection, record, permissions }) === false) {
        return [];
      }
      return [{ key, label: t(action.labelKey), onSelect: () => setOpenAction(action) }];
    }),
    ...(page.slotActions ?? []).map(
      ({ key, label, icon, route, params }): MenuItem => ({
        key,
        label,
        ...(icon === undefined ? {} : { icon }),
        ...(route === undefined ? { disabled: true } : {}),
        onSelect: () => {
          if (route !== undefined) {
            navigation.navigate(route, params);
          }
        },
      }),
    ),
  ];

  const context = useMemo<RecordContextValue>(
    () => ({ collection, schema, record, etag, reload, canEdit, fields, references, routes }),
    [collection, schema, record, etag, reload, canEdit, fields, references, routes],
  );
  const ActionDialog = openAction?.Dialog;
  const headerActions = (
    <>
      {pending === null ? null : (
        <Badge tone="warning" testId="record-approval-badge" className="kn-approval-badge gap-1">
          {pending.locked.update ? <Icon name="lock" className="size-3" /> : null}
          {t('blocks.detail.approvalPending')}
          {pending.locked.update ? <VisuallyHidden>{t('blocks.detail.approvalLocked')}</VisuallyHidden> : null}
        </Badge>
      )}
      <FavoriteToggle />
      {canEdit && editRoute !== undefined ? (
        <Button asChild variant="secondary" testId="edit-button">
          <RouteLink route={editRoute} params={{ collection, id: record.id }}>
            <Icon name="pencil" />
            {t('blocks.detail.edit')}
          </RouteLink>
        </Button>
      ) : null}
      {menu.length === 0 ? null : (
        <Menu
          items={menu}
          trigger={
            <Button variant="secondary" size="icon" aria-label={t('blocks.detail.moreActions')}>
              <Icon name="ellipsis" />
            </Button>
          }
        />
      )}
    </>
  );
  const main = body ?? (
    <>
      <dl
        data-testid="field-values"
        className="kn-record-values m-0 grid gap-x-4 gap-y-1 min-[480px]:grid-cols-[minmax(10rem,12rem)_1fr]"
      >
        {fields.map((field) => (
          <div key={field.name} className="contents">
            <dt className="font-medium text-muted-fg text-xs min-[480px]:pt-1">{fieldLabel(field)}</dt>
            <dd className="m-0 min-w-0 text-fg">
              <RecordFieldBody field={field} />
            </dd>
          </div>
        ))}
      </dl>
      {(schema.relatedLists ?? []).map((related) => (
        <RelatedList
          key={`${related.collection}.${related.field}`}
          collection={related.collection}
          field={related.field}
          title={related.displayName}
        />
      ))}
    </>
  );
  const slotRail = page.rail;
  const tracked = schema.trackHistory === true;
  const slotTabs = useMemo(
    () => [
      ...(page.tabs ?? NO_TABS),
      ...(tracked ? [{ name: HISTORY_TAB, label: t('blocks.history.tab'), content: <RecordHistory /> }] : []),
    ],
    [page.tabs, tracked, t],
  );
  const content =
    tabs === undefined && slotTabs.length === 0 ? (
      main
    ) : (
      <RecordTabs
        own={tabs}
        slotTabs={slotTabs}
        tab={page.tab ?? openedTab}
        onTabChange={(name) => {
          setOpenedTab(undefined);
          page.onTabChange?.(name);
        }}
      >
        {main}
      </RecordTabs>
    );
  return (
    <Page testId="record-detail" className="kn-record-detail">
      <RecordContext.Provider value={context}>
        <RecordPageChildren>
          <RecordVersion.Provider value={selection}>
            {header === undefined ? (
              <PageHeader title={displayValue(record, schema)} actions={headerActions} />
            ) : (
              <div className="flex flex-wrap items-start justify-between gap-2">
                <div className="min-w-0 flex-1">{header}</div>
                <div className="flex flex-wrap items-center gap-2">{headerActions}</div>
              </div>
            )}
            <WithRail
              rail={
                <>
                  {rail}
                  {slotRail}
                </>
              }
              shown={rail !== undefined || (slotRail !== undefined && slotRail !== null)}
            >
              {content}
              {footer}
              {!schema.systemCollection && (
                <details
                  className="mt-4 rounded-lg border border-border p-4"
                  onToggle={(event) => setShowActivity(event.currentTarget.open)}
                >
                  <summary className="cursor-pointer font-medium">{t('blocks.activity.title')}</summary>
                  {showActivity && (
                    <Suspense fallback={null}>
                      <ActivityPanel />
                    </Suspense>
                  )}
                </details>
              )}
            </WithRail>
          </RecordVersion.Provider>
        </RecordPageChildren>
      </RecordContext.Provider>
      <ConfirmDialog
        open={confirming}
        onOpenChange={setConfirming}
        title={t('blocks.delete.title')}
        description={t('blocks.delete.description')}
        onConfirm={async (force) => {
          await remove.mutateAsync({ id: record.id, ifMatch: etag, confirmDestructive: force });
        }}
        onDone={() => {
          if (listRoute !== undefined) {
            navigation.navigate(listRoute, { collection });
          }
          toast(t('blocks.delete.done'), 'success');
        }}
      />
      {ActionDialog === undefined ? null : (
        <ActionDialog collection={collection} record={record} close={() => setOpenAction(null)} />
      )}
    </Page>
  );
}

/** The field's inline edit or value, as the page's record and the caller allow (spec p2/34 R6, R7). */
export function RecordFieldBody({
  field,
  editable = true,
}: {
  readonly field: CollectionSchemaField;
  /** False narrows a field the caller could edit; true never widens one. */
  readonly editable?: boolean;
}): ReactNode {
  const { permissions } = useBlocks();
  const context = useContext(RecordContext);
  if (context === null) {
    return null;
  }
  const { collection, schema, record, etag, reload, canEdit, references } = context;
  if (editable && canEdit && isEditable(field, schema, permissions, 'update')) {
    return (
      <InlineField
        collection={collection}
        field={field}
        record={record}
        etag={etag}
        references={references}
        reload={reload}
      />
    );
  }
  return (
    <div className="min-[480px]:py-1">
      <FieldValue
        field={field}
        value={fieldValue(record, field.name)}
        reference={referenceOf(references, field, record)}
        attributes={record.attributes}
        diagnostic={record.meta?.formulaErrors?.[field.name]}
        map
      />
    </div>
  );
}

/** The body as the first tab, then the view's own tabs, then the slot's (spec p2/34 R21). */
function RecordTabs({
  own,
  slotTabs,
  tab,
  onTabChange,
  children,
}: {
  readonly own: ReactNode;
  readonly slotTabs: readonly RecordSlotTab[];
  readonly tab: string | undefined;
  readonly onTabChange: ((name: string) => void) | undefined;
  readonly children: ReactNode;
}): ReactNode {
  const t = useT();
  const [ownTabs, setOwnTabs] = useState<readonly SectionTab[]>([]);
  const [localTab, setLocalTab] = useState(DETAILS_TAB);
  const register = useCallback<SectionTabRegister>((tab) => {
    setOwnTabs((current) => [...current, tab]);
    return () => setOwnTabs((current) => current.filter((candidate) => candidate.name !== tab.name));
  }, []);
  const names = [DETAILS_TAB, ...[...ownTabs, ...slotTabs].map(({ name }) => name)];
  const wanted = tab ?? localTab;
  return (
    <TabList
      testId="record-tabs"
      label={t('blocks.detail.tabs')}
      value={names.includes(wanted) ? wanted : DETAILS_TAB}
      onValueChange={(name) => {
        setLocalTab(name);
        onTabChange?.(name);
      }}
      tabs={[
        { value: DETAILS_TAB, label: t('blocks.detail.details') },
        ...ownTabs.map(({ name, label, count }) => ({ value: name, label, ...(count === undefined ? {} : { count }) })),
        ...slotTabs.map(({ name, label }) => ({ value: name, label })),
      ]}
    >
      <TabsPanel value={DETAILS_TAB}>
        <div className="flex flex-col gap-4">{children}</div>
      </TabsPanel>
      <SectionTabs.Provider value={register}>{own}</SectionTabs.Provider>
      {slotTabs.map(({ name, content }) => (
        <TabsPanel key={name} value={name}>
          {content}
        </TabsPanel>
      ))}
    </TabList>
  );
}

/**
 * The body beside its rail, which takes space only once something is in it (spec p2/34 R21): a
 * given `rail` or a slot assignment's item, each a block that shows.
 */
function WithRail({
  rail,
  shown,
  children,
}: {
  readonly rail: ReactNode;
  readonly shown: boolean;
  readonly children: ReactNode;
}): ReactNode {
  const t = useT();
  return (
    <div className={cn('grid gap-4', shown && 'min-[960px]:grid-cols-[minmax(0,1fr)_20rem]')}>
      <div className="flex min-w-0 flex-col gap-4">{children}</div>
      <aside data-testid="record-rail" aria-label={t('blocks.detail.rail')} hidden={!shown}>
        <div className="flex flex-col gap-3">{rail}</div>
      </aside>
    </div>
  );
}

interface InlineFieldProps {
  readonly collection: string;
  readonly field: CollectionSchemaField;
  readonly record: JsonApiResource;
  readonly etag: string | null;
  readonly references: ReferenceLabels;
  readonly reload: () => Promise<void>;
}

/**
 * One field's inline edit (spec p1/11 → Record detail, C10). Display: a button with the value.
 * Edit: the field's control with its label; Enter (Ctrl+Enter in a multi-line control) or blur
 * saves the one field with `If-Match`, Escape cancels; the page stays.
 */
function InlineField({ collection, field, record, etag, references, reload }: InlineFieldProps): ReactNode {
  const t = useT();
  const { rendererOf, companionsOf, storageTypeOf } = useRenderers();
  const renderer = rendererOf(field);
  const currencies = useCurrencies({ enabled: renderer === 'money' });
  const update = useUpdateRecord(collection);
  const [editing, setEditing] = useState(false);
  const [value, setValue] = useState<ControlValue>(null);
  const [error, setError] = useState<string | null>(null);
  const [conflict, setConflict] = useState(false);
  const saving = useRef(false);
  const original = fieldValue(record, field.name);

  function start(): void {
    setValue(toControlValue(renderer, original, companionValues(field, companionsOf(field), record.attributes)));
    setError(null);
    setEditing(true);
  }

  function cancel(): void {
    setEditing(false);
    setError(null);
  }

  async function commit(): Promise<void> {
    if (saving.current || conflict) {
      return;
    }
    const converted = fromControlValue(field, renderer, value, t, storageTypeOf(field), currencies);
    if (!converted.ok) {
      setError(converted.error);
      return;
    }
    const companions = converted.companions ?? {};
    const same = (a: unknown, b: unknown): boolean => JSON.stringify(a) === JSON.stringify(b ?? null);
    if (
      same(converted.value, original) &&
      Object.entries(companions).every(([name, companion]) => same(companion, record.attributes[name]))
    ) {
      cancel();
      return;
    }
    saving.current = true;
    try {
      await update.mutateAsync({
        id: record.id,
        ...recordWrite([field], { [field.name]: converted.value, ...companions }),
        ifMatch: etag,
      });
      setEditing(false);
      setError(null);
    } catch (failure) {
      const kind = classifyError(failure);
      if (kind === 'stale-write') {
        setConflict(true);
      } else if (kind === 'field-errors' || kind === 'unique-violation') {
        const found = isApiError(failure) ? fieldErrors(failure) : { fields: {}, summary: [] };
        const messages = [...(found.fields[field.name] ?? []), ...found.summary];
        setError(messages.length > 0 ? messages.join(' ') : t('blocks.error.title'));
      } else {
        toast(isApiError(failure) && failure.detail !== null ? failure.detail : t('blocks.error.title'), 'danger');
      }
    } finally {
      saving.current = false;
    }
  }

  function onKeyDown(event: KeyboardEvent<HTMLDivElement>): void {
    // Keys from a portal (the conflict dialog) bubble here through React; they are not the field's.
    if (event.defaultPrevented || !event.currentTarget.contains(event.target as Node)) {
      return;
    }
    const multiLine = renderer === 'textarea' || renderer === 'json' || renderer === 'rich_text';
    if (event.key === 'Enter' && (!multiLine || event.ctrlKey || event.metaKey)) {
      event.preventDefault();
      void commit();
    } else if (event.key === 'Escape') {
      event.preventDefault();
      cancel();
    }
  }

  const navigation = useBlocks().navigation;
  const testId = `inline-field-${field.name}`;
  const reference = referenceOf(references, field, record);
  if (!editing && reference && !reference.labelOnly && navigation.recordRoute?.(reference.collection, reference.id)) {
    return (
      <div data-testid={testId} className="flex items-center gap-2">
        <FieldValue field={field} value={original} reference={reference} attributes={record.attributes} />
        <Button
          variant="ghost"
          size="icon"
          aria-label={t('blocks.detail.editField', { field: fieldLabel(field) })}
          onClick={start}
        >
          <Icon name="pencil" />
        </Button>
      </div>
    );
  }
  if (!editing) {
    return (
      <div data-testid={testId}>
        <button
          type="button"
          onClick={start}
          className="group flex w-full items-start justify-between gap-2 rounded-md px-2 py-1 text-left hover:bg-accent focus-visible:outline-2 focus-visible:outline-ring sm:-mx-2"
        >
          <FieldValue
            field={field}
            value={original}
            reference={reference}
            linkReference={false}
            attributes={record.attributes}
            diagnostic={record.meta?.formulaErrors?.[field.name]}
            map
          />
          <Icon
            name="pencil"
            className="size-4 shrink-0 text-muted-fg opacity-0 group-hover:opacity-100 group-focus-visible:opacity-100"
          />
          <VisuallyHidden>{t('blocks.detail.editField', { field: fieldLabel(field) })}</VisuallyHidden>
        </button>
      </div>
    );
  }
  return (
    // biome-ignore lint/a11y/noStaticElementInteractions: keys bubble from the field's control
    <div data-testid={testId} onKeyDown={onKeyDown}>
      <FieldControl
        recordValues={record.attributes}
        id={`inline-${field.name}`}
        field={field}
        value={value}
        onChange={(next) => {
          setValue(next);
          setError(null);
        }}
        onBlur={() => void commit()}
        error={error}
        focusOnMount
      />
      <RecordConflictDialog
        open={conflict}
        onKeepEditing={() => setConflict(false)}
        onReload={() => {
          setConflict(false);
          cancel();
          void reload();
        }}
      />
    </div>
  );
}

// ---- kn.record-detail in a view: drawn from the shared core's model ----

/**
 * `kn.record-detail` in a view (kn-dev spec p2/46 R25, R27, R46): the core reads the record and
 * decides its title, approval strip, Edit, More actions, fields with their inline edit, related
 * lists, tabs (`groups`) and whether the rail shows; this draws them with `RecordDetail`'s DOM and
 * test ids. The slot assignments of the host route (spec p2/34 R19–R21) are the host's content,
 * read from `RecordPageProvider` as the standalone block reads them: `slotActions` join More
 * actions, `tabs` follow the view's own tabs, `rail` joins the rail, `tab` and `onTabChange`
 * keep the open tab in the page's URL.
 */
export function RecordDetailNode({
  model,
  slots,
  slotIds,
  dispatch,
}: ViewComponentProps<RenderModelRecordDetail>): ReactNode {
  const t = useT();
  const page = useRecordPage();
  // The view's child nodes (groups and tabs), drawn by the open view's `NodeView`.
  const NodeView = useContext(ChildNodeContext);
  const { navigation, permissions, recordActions } = useBlocks();
  const [localTab, setLocalTab] = useState<string | undefined>(undefined);
  const [showActivity, setShowActivity] = useState(false);
  const [openAction, setOpenAction] = useState<RecordAction | null>(null);
  const [version, setVersion] = useState(() => versionParam(navigation.query?.('version')));
  const { onTabChange, publish } = page;
  // The record, published to the page for host code beside the block (ui-ledger R23).
  const shown = model?.status === 'ready' ? (model.record as JsonApiResource | undefined) : undefined;
  const shownCollection = model?.collection ?? '';
  const send = useRef(dispatch);
  send.current = dispatch;
  useEffect(() => {
    if (publish === undefined || shown === undefined) return;
    publish({ collection: shownCollection, record: shown, reload: () => send.current('reloadRecord') });
    return () => publish(null);
  }, [publish, shown, shownCollection]);
  const selection = useMemo<RecordVersionSelection>(
    () => ({
      version,
      open: (number) => {
        setVersion(number);
        setLocalTab(HISTORY_TAB);
        onTabChange?.(HISTORY_TAB);
      },
      back: () => setVersion(null),
    }),
    [version, onTabChange],
  );
  if (model === undefined || model.status === 'loading') {
    return (
      <Page testId="record-detail" className="kn-record-detail" aria-busy="true">
        <VisuallyHidden>{model?.loadingText ?? t('blocks.detail.loading')}</VisuallyHidden>
        <Skeleton className="h-8 w-64" />
        <Skeleton className="h-48 w-full" />
      </Page>
    );
  }
  if (model.status === 'error') {
    return (
      <Page testId="record-detail" className="kn-record-detail">
        <ModelError error={model.error} what="record" onRetry={() => dispatch('$retry')} />
      </Page>
    );
  }
  const filled = (slot: string): boolean => (slotIds[slot]?.length ?? 0) > 0;
  const approval = model.approval;
  const collection = model.collection ?? '';
  const record = model.record as JsonApiResource | undefined;
  // The route's record actions are the web host's own dialogs (`recordActions`), opened here with
  // the record as read; the core's `action {key}` is for a native host's `recordAction` effect.
  const actionKeys = new Set((model.actions ?? []).map(({ key }) => key));
  const menu: MenuItem[] = [
    ...(model.menu ?? [])
      .filter(({ key }) => !actionKeys.has(key))
      .map(
        (item): MenuItem =>
          isDataAction(item)
            ? dataMenuItem(item, dispatch, (route, params, query) =>
                navigation.navigate(route, params, query === undefined ? undefined : { query }),
              )
            : {
                key: item.key,
                label: item.label,
                ...(item.key === 'delete' ? { icon: 'trash', testId: 'delete-button' } : {}),
                ...(item.tone === 'danger' ? { tone: item.tone } : {}),
                onSelect: () => dispatch(item.key),
              },
      ),
    ...(model.actions ?? []).flatMap(({ key }): MenuItem[] => {
      const action = recordActions[key];
      if (
        action === undefined ||
        record === undefined ||
        action.visible?.({ collection, record, permissions }) === false
      ) {
        return [];
      }
      return [{ key, label: t(action.labelKey), onSelect: () => setOpenAction(action) }];
    }),
    ...(page.slotActions ?? []).map(
      ({ key, label, icon, route, params }): MenuItem => ({
        key,
        label,
        ...(icon === undefined ? {} : { icon }),
        ...(route === undefined ? { disabled: true } : {}),
        onSelect: () => {
          if (route !== undefined) {
            navigation.navigate(route, params);
          }
        },
      }),
    ),
  ];
  const headerActions = (
    <>
      {model.open === undefined || model.open === null ? null : (
        // Kn-dev spec p8/10 R18: a read-only session's own page, opened in Kelta.
        <Button asChild variant="secondary" testId="open-in-kelta">
          <RouteLink route={model.open.route} params={model.open.params}>
            {t('blocks.detail.openInKelta')}
          </RouteLink>
        </Button>
      )}
      {model.favorite === undefined || model.favorite === null ? null : (
        <FavoriteToggle route={model.favorite.route} params={model.favorite.params} />
      )}
      {(model.primaryActions ?? []).length === 0 ? null : (
        // Kn-dev spec p8/23 R16: the data-defined primary actions of a page with no
        // `kn.record-header` of its own to hold them.
        <ActionButtons items={model.primaryActions ?? []} dispatch={dispatch} />
      )}
      {model.edit === undefined || model.edit === null ? null : (
        <Button asChild variant="secondary" testId="edit-button">
          <RouteLink route={model.edit.link.route} params={model.edit.link.params}>
            <Icon name="pencil" />
            {model.edit.label}
          </RouteLink>
        </Button>
      )}
      {menu.length === 0 ? null : (
        <Menu
          items={menu}
          trigger={
            <Button variant="secondary" size="icon" aria-label={model.menuLabel ?? t('blocks.detail.moreActions')}>
              <Icon name="ellipsis" />
            </Button>
          }
        />
      )}
    </>
  );
  // The `tabs` slot's groups draw below the fields as collapsible groups of tabs (the core's
  // `relatedGroups`); its other sections are tabs.
  const groupIds = new Set(model.relatedGroups ?? []);
  const tabIds = slotIds.tabs ?? [];
  const groupNodes = tabIds.filter((nodeId) => groupIds.has(nodeId));
  const tabNodes = tabIds.filter((nodeId) => !groupIds.has(nodeId));
  const fieldsAndLists = filled('body') ? (
    slots.body
  ) : (
    <>
      <dl
        data-testid="field-values"
        className="kn-record-values m-0 grid gap-x-4 gap-y-1 min-[480px]:grid-cols-[minmax(10rem,12rem)_1fr]"
      >
        {(model.fields ?? []).map((field) => (
          <div key={field.field} className="contents">
            <dt className="font-medium text-muted-fg text-xs min-[480px]:pt-1">{field.label}</dt>
            <dd className="m-0 min-w-0 text-fg">
              <InlineFieldView field={field} dispatch={dispatch} />
            </dd>
          </div>
        ))}
      </dl>
      {(model.relatedLists ?? []).map((related, index) => {
        const list = related.list ?? index;
        return (
          <RelatedListView
            key={list}
            model={related}
            onPage={(number) => dispatch('relatedPage', { list, number })}
            onRetry={() => dispatch('retryRelated', { list })}
          />
        );
      })}
    </>
  );
  const main =
    groupNodes.length === 0 ? (
      fieldsAndLists
    ) : (
      <div className="flex min-w-0 flex-col gap-3">
        {fieldsAndLists}
        {NodeView === null ? null : groupNodes.map((nodeId) => <NodeView key={nodeId} id={nodeId} />)}
      </div>
    );
  // The core's tabs (Details, the view's sections, History, and what arrives after it, kn-dev spec p11/07
  // R6), with the route's slot tabs before History.
  const groups = model.groups ?? [];
  const historyAt = groups.findIndex(({ name }) => name === HISTORY_TAB);
  const before = historyAt < 0 ? groups : groups.slice(0, historyAt);
  const slotTabs = page.tabs ?? NO_TABS;
  const own = new Set(groups.map(({ name }) => name));
  const tabs =
    groups.length === 0 && slotTabs.length === 0
      ? []
      : [
          ...(groups.length === 0 ? [{ name: DETAILS_TAB, label: t('blocks.detail.details') }] : []),
          ...before,
          ...slotTabs.map(({ name, label }) => ({ name, label })),
          ...groups.slice(before.length),
        ];
  const wanted = page.tab ?? localTab ?? model.tab ?? DETAILS_TAB;
  const content =
    tabs.length === 0 ? (
      main
    ) : (
      <TabList
        testId="record-tabs"
        label={model.tabsLabel ?? t('blocks.detail.tabs')}
        value={tabs.some(({ name }) => name === wanted) ? wanted : DETAILS_TAB}
        onValueChange={(name) => {
          setLocalTab(name);
          if (own.has(name)) {
            dispatch('tab', { name });
          }
          page.onTabChange?.(name);
        }}
        tabs={tabs.map((tab) => ({
          value: tab.name,
          label: tab.label,
          // A section tab's count (kn-dev spec ops/ui-ledger R13, R23), zero included.
          ...('count' in tab && typeof tab.count === 'number' ? { count: tab.count } : {}),
        }))}
      >
        <TabsPanel value={DETAILS_TAB}>
          <div className="flex flex-col gap-4">{main}</div>
        </TabsPanel>
        {groupNodes.length === 0 || NodeView === null
          ? slots.tabs
          : tabNodes.map((nodeId) => <NodeView key={nodeId} id={nodeId} />)}
        {slotTabs.map(({ name, content: tab }) => (
          <TabsPanel key={name} value={name}>
            {tab}
          </TabsPanel>
        ))}
        {own.has(HISTORY_TAB) && record !== undefined ? (
          <TabsPanel value={HISTORY_TAB}>
            <RecordHistoryPanel collection={collection} id={record.id} />
          </TabsPanel>
        ) : null}
      </TabList>
    );
  const slotRail = page.rail;
  const railShown = model.rail === true || (slotRail !== undefined && slotRail !== null);
  const deleting = model.deleting;
  return (
    <Page testId="record-detail" className="kn-record-detail">
      <ModelRecordContext
        collection={collection}
        record={record}
        locked={approval?.locked === true}
        etag={model.etag ?? null}
        reload={() => dispatch('reloadRecord')}
      >
        <RecordPageChildren>
          <RecordVersion.Provider value={selection}>
            {filled('header') ? (
              <div className="flex flex-wrap items-start justify-between gap-2">
                <div className="min-w-0 flex-1">{slots.header}</div>
                <div className="flex flex-wrap items-center gap-2">{headerActions}</div>
              </div>
            ) : (
              <PageHeader title={model.title ?? ''} actions={headerActions} />
            )}
            {approval === undefined ? null : (
              <ApprovalStrip
                approval={approval}
                offered={(key) => {
                  const action = recordActions[key];
                  return record !== undefined && action?.visible?.({ collection, record, permissions }) !== false
                    ? action
                    : undefined;
                }}
                onAction={setOpenAction}
              />
            )}
            {/* The rail sits beside the main column from 960 px, under it below (ui-ledger R24); nothing sticks. */}
            <div className={cn('grid gap-4', railShown && 'min-[960px]:grid-cols-[minmax(0,1fr)_20rem]')}>
              <div className="flex min-w-0 flex-col gap-4">
                {content}
                {slots.footer}
                {model.systemCollection === false && model.activityPlaced !== true && record !== undefined ? (
                  <details
                    className="mt-4 rounded-lg border border-border p-4"
                    onToggle={(event) => setShowActivity(event.currentTarget.open)}
                  >
                    <summary className="cursor-pointer font-medium">{t('blocks.activity.title')}</summary>
                    {showActivity && (
                      <Suspense fallback={null}>
                        <ActivityPanelOf
                          collection={collection}
                          record={record}
                          tracked={model.trackHistory === true}
                        />
                      </Suspense>
                    )}
                  </details>
                ) : null}
              </div>
              <aside
                data-testid="record-rail"
                aria-label={model.railLabel ?? t('blocks.detail.rail')}
                hidden={!railShown}
              >
                <div className="flex flex-col gap-3">
                  {slots.rail}
                  {slotRail}
                </div>
              </aside>
            </div>
          </RecordVersion.Provider>
        </RecordPageChildren>
      </ModelRecordContext>
      <RecordConflictDialog
        open={model.conflict !== undefined}
        onKeepEditing={() => dispatch('keepEditing')}
        onReload={() => dispatch('reloadRecord')}
      />
      <AlertDialog
        open={deleting !== undefined}
        onOpenChange={(open) => {
          if (!open) dispatch('cancelDelete');
        }}
        title={deleting?.title ?? ''}
        description={deleting?.description ?? ''}
        confirmLabel={deleting?.confirmLabel ?? t('blocks.delete.confirm')}
        confirmTestId="confirm-dialog-confirm"
        busy={deleting?.busy === true}
        onConfirm={() => dispatch('confirmDelete')}
      >
        {deleting?.error ? (
          <ErrorMessage
            title={deleting.error.title}
            detail={deleting.error.detail}
            requestId={deleting.error.requestId}
          />
        ) : null}
      </AlertDialog>
      {openAction === null || record === undefined ? null : (
        <RecordPageCurrent current={{ collection, record, reload: () => dispatch('reloadRecord') }}>
          <openAction.Dialog collection={collection} record={record} close={() => setOpenAction(null)} />
        </RecordPageCurrent>
      )}
    </Page>
  );
}

/**
 * The approval strip (kn-dev spec p8/36 R31, R32): what waits, who asked, when and why, and the
 * decision's buttons, each the host's own record action. One the host lacks draws no button.
 */
function ApprovalStrip({
  approval,
  offered,
  onAction,
}: {
  readonly approval: NonNullable<RenderModelRecordDetail['approval']>;
  readonly offered: (key: string) => RecordAction | undefined;
  readonly onAction: (action: RecordAction) => void;
}): ReactNode {
  const t = useT();
  const id = useId();
  const buttons = approval.actions.flatMap(({ key, tone }) => {
    const action = offered(key);
    return action === undefined ? [] : [{ key, tone, action }];
  });
  return (
    <section
      data-testid="record-approval"
      aria-labelledby={id}
      className="kn-approval-strip flex flex-wrap items-center justify-between gap-3 rounded-md border border-border bg-surface p-3"
    >
      <div className="flex min-w-0 flex-1 flex-col gap-1 text-sm">
        <p id={id} className="m-0 flex flex-wrap items-center gap-2 font-medium text-fg">
          {approval.locked ? <Icon name="lock" className="size-4 text-muted-fg" /> : null}
          <span>{approval.label}</span>
          {approval.step === null ? null : (
            <Badge tone="warning" testId="record-approval-step">
              {approval.step}
            </Badge>
          )}
          {approval.lockedLabel === null ? null : <VisuallyHidden>{approval.lockedLabel}</VisuallyHidden>}
        </p>
        {approval.asked === null ? null : (
          <p data-testid="record-approval-asked" className="m-0 text-muted-fg">
            {approval.asked}
          </p>
        )}
        {approval.comment === null ? null : (
          <p data-testid="record-approval-comment" className="m-0 whitespace-pre-line text-fg [overflow-wrap:anywhere]">
            {approval.comment}
          </p>
        )}
      </div>
      {buttons.length === 0 ? null : (
        <div className="flex flex-wrap gap-2">
          {buttons.map(({ key, tone, action }) => (
            <Button
              key={key}
              variant={tone === 'primary' ? 'primary' : 'secondary'}
              testId="record-approval-action"
              data-key={key}
              onClick={() => onAction(action)}
            >
              {t(action.labelKey)}
            </Button>
          ))}
        </div>
      )}
    </section>
  );
}

/**
 * `RecordContext` under a view's `kn.record-detail`, from the core's `record` and `collection`,
 * for the host content in its slots (the route's slot tabs and rail, shell slot views, code
 * blocks) that reads it as under the standalone detail. The collection's definition and the
 * reference labels are the host's own reads, as the standalone block's; `etag` is the core's, and
 * `reload` reads the record again through the core.
 */
function ModelRecordContext({
  collection,
  record,
  locked,
  etag,
  reload,
  children,
}: {
  readonly etag: string | null;
  readonly collection: string;
  readonly record: JsonApiResource | undefined;
  readonly locked: boolean;
  readonly reload: () => void;
  readonly children: ReactNode;
}): ReactNode {
  const { permissions } = useBlocks();
  const page = useRecordPage();
  const schema = useCollectionDefinition(collection);
  const fields = useMemo(
    () => (schema.data === undefined ? NO_FIELDS : readableFields(schema.data, permissions)),
    [schema.data, permissions],
  );
  // The core labelled the record's references for its own nodes; every record block under a view
  // draws the core's model, so reading the targets again here only repeated those reads (one
  // definition and one record read per target). A reference still shows its relationship's label.
  const routes = page.routes ?? NO_ROUTES;
  const value = useMemo<RecordContextValue | null>(
    () =>
      schema.data === undefined || record === undefined
        ? null
        : {
            collection,
            schema: schema.data,
            record,
            etag,
            reload: async () => reload(),
            canEdit: !schema.data.readOnly && objectPermission(permissions, collection).canEdit && !locked,
            fields,
            references: NO_REFERENCES,
            routes,
          },
    [collection, schema.data, record, etag, reload, permissions, locked, fields, routes],
  );
  return <RecordContext.Provider value={value}>{children}</RecordContext.Provider>;
}

const NO_FIELDS: readonly CollectionSchemaField[] = [];
const NO_REFERENCES: ReferenceLabels = new Map();
