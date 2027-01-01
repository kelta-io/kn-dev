/**
 * `kn.record-list` on the view path (kn-dev spec p1/11 → Record list, p2/28, p2/46 R24–R30): the
 * shared core reads the definition, the pages, the views and the totals, keeps the list's state and
 * URL, and gives everything shown as `render-models/kn.record-list.v1`. This draws that model with
 * the standalone `RecordList`'s markup and test ids and sends what the user does as the model's
 * events. It reads nothing and decides nothing.
 */
import type { RenderModelRecordList } from '@kn/protocol';
import {
  AlertDialog,
  Button,
  Checkbox,
  DENSITIES,
  Dialog,
  EmptyState,
  ErrorMessage,
  Icon,
  Input,
  isDensity,
  Label,
  Menu,
  NativeSelect,
  Page,
  PageHeader,
  Skeleton,
  Switch,
  Toolbar,
  useT,
  VisuallyHidden,
} from '@kn/ui';
import { type ReactNode, useId } from 'react';
import { BlockError } from '../BlockError.tsx';
import { RouteLink, useBlocks } from '../context.tsx';
import { FavoriteToggle } from '../FavoriteToggle.tsx';
import { MoveFrame } from '../move/Move.tsx';
import { useRecordPage } from '../record-page.tsx';
import { SearchBox } from '../SearchBox.tsx';
import type { ViewComponentProps } from '../view-runtime/registry.tsx';
import { ColumnChooserPanel } from './ColumnChooser.tsx';
import { FilterBuilderPanel } from './FilterBuilder.tsx';
import { ListModeMenu } from './ListModePicker.tsx';
import { apiErrorOf, CalendarBody, GalleryBody, KanbanBody, type Pager, SplitBody, TableBody } from './ModelBodies.tsx';
import { BulkBar, BulkConfirm, BulkJob, ExportMenu, ReportButton, SelectionAnnouncer } from './Selection.tsx';
import { isListMode } from './state.ts';
import { ViewSelector } from './ViewSelector.tsx';

type Model = RenderModelRecordList;
type Dispatch = ViewComponentProps['dispatch'];

function Busy({ text }: { readonly text: string }): ReactNode {
  return (
    <div aria-busy="true" className="flex flex-col gap-2">
      <VisuallyHidden>{text}</VisuallyHidden>
      <Skeleton className="h-9 w-full" />
      <Skeleton className="h-9 w-full" />
      <Skeleton className="h-9 w-full" />
    </div>
  );
}

function Header({ model }: { readonly model: Model }): ReactNode {
  const create = model.create ?? null;
  const favorite = model.favorite ?? null;
  return (
    <PageHeader
      title={model.title}
      actions={
        <>
          {favorite === null ? null : <FavoriteToggle route={favorite.route} params={favorite.params} />}
          {create === null ? null : (
            <Button asChild testId="new-button">
              <RouteLink route={create.link.route} params={create.link.params}>
                <Icon name="plus" />
                {create.label}
              </RouteLink>
            </Button>
          )}
        </>
      }
    />
  );
}

function Search({ model, dispatch }: { readonly model: Model; readonly dispatch: Dispatch }): ReactNode {
  const search = model.search ?? null;
  if (search === null) return null;
  return (
    <SearchBox
      label={search.label}
      placeholder={search.placeholder}
      initialValue={search.text}
      onSearch={(text) => dispatch('search', { text })}
    />
  );
}

type Filter = NonNullable<Model['filters']>[number];

/** A list filter: a text input, a native select or a switch, with test id `filter-<field>`. */
function FilterControl({ filter, dispatch }: { readonly filter: Filter; readonly dispatch: Dispatch }): ReactNode {
  const id = `filter-control-${filter.field}`;
  const testId = `filter-${filter.field}`;
  const label = filter.label ?? '';
  switch (filter.control) {
    case 'text':
      return (
        <div className="flex flex-col gap-1.5">
          <Label htmlFor={id}>{label}</Label>
          <Input
            id={id}
            testId={testId}
            value={filter.text}
            aria-invalid={filter.error === null ? undefined : true}
            aria-describedby={filter.error === null ? undefined : `${id}-error`}
            onChange={(event) => dispatch('filterText', { field: filter.field, text: event.target.value })}
          />
          {filter.error === null ? null : (
            <span id={`${id}-error`} role="alert">
              {filter.error}
            </span>
          )}
        </div>
      );
    case 'select':
      return (
        <div className="flex flex-col gap-1.5">
          <Label htmlFor={id}>{label}</Label>
          <NativeSelect
            id={id}
            testId={testId}
            value={typeof filter.value === 'string' ? filter.value : ''}
            onChange={(event) => dispatch('filter', { field: filter.field, value: event.target.value })}
          >
            {filter.options.map((option) => (
              <option key={String(option.value)} value={String(option.value)}>
                {String(option.label)}
              </option>
            ))}
          </NativeSelect>
        </div>
      );
    case 'toggle':
      return (
        <div className="flex h-[var(--kn-control-height)] items-center gap-2">
          <Switch
            id={id}
            testId={testId}
            checked={filter.value === true}
            onCheckedChange={(checked) => dispatch('filter', { field: filter.field, value: checked })}
          />
          <Label htmlFor={id} className="normal-case tracking-normal">
            {label}
          </Label>
        </div>
      );
    default:
      return null;
  }
}

/** The row delete's confirmation: `confirm`, then `cascade` with the count (spec p1/11 → Errors). */
function DeleteDialog({ model, dispatch }: { readonly model: Model; readonly dispatch: Dispatch }): ReactNode {
  const t = useT();
  const deleting = model.deleting;
  const error = deleting?.error ?? null;
  return (
    <AlertDialog
      // A new stage is a new dialog, as the standalone list's two.
      key={deleting?.stage ?? 'closed'}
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
      {error === null ? null : <ErrorMessage title={error.title} detail={error.detail} requestId={error.requestId} />}
    </AlertDialog>
  );
}

/** The bulk bar or the job panel, the live region and the confirmation (kn-dev spec p8/26). */
function BulkParts({ model, dispatch }: { readonly model: Model; readonly dispatch: Dispatch }): ReactNode {
  return (
    <>
      <SelectionAnnouncer selection={model.selection} />
      <BulkBar model={model} dispatch={dispatch} />
      <BulkJob model={model} dispatch={dispatch} />
      <BulkConfirm model={model} dispatch={dispatch} />
    </>
  );
}

function pager(model: Model, dispatch: Dispatch, pagination: Model['pagination']): Pager | undefined {
  if (pagination === undefined) return undefined;
  return { pagination, list: model.title, dispatch };
}

/** The list without views: search, the route's filters, the table and its pages. */
function PlainList({ model, dispatch }: { readonly model: Model; readonly dispatch: Dispatch }): ReactNode {
  const { toolbar } = useRecordPage();
  const filters = model.filters ?? [];
  const list = model.list;
  let body: ReactNode;
  if (list === undefined || list.status === 'loading') {
    body = <Busy text={model.loadingText ?? ''} />;
  } else if (list.status === 'error') {
    body = <BlockError error={apiErrorOf(list.error)} onRetry={() => dispatch('retryList')} what="collection" />;
  } else if ((model.rows ?? []).length === 0) {
    body = <EmptyState title={model.emptyText ?? ''} {...hintOf(model)} />;
  } else {
    body = (
      <TableBody
        label={model.title}
        columns={model.columns ?? []}
        rows={model.rows ?? []}
        actionsLabel={model.actionsLabel}
        fetching={list.fetching}
        numbered={false}
        pager={pager(model, dispatch, model.pagination)}
        selection={model.selection}
        dispatch={dispatch}
      />
    );
  }
  const exporting = model.export !== undefined || model.report !== undefined;
  return (
    <>
      {(model.search ?? null) === null && filters.length === 0 && toolbar === undefined && !exporting ? null : (
        <Toolbar label={model.filtersLabel ?? ''} className="flex flex-wrap items-end gap-3">
          <Search model={model} dispatch={dispatch} />
          {filters.map((filter) => (
            <FilterControl key={filter.field} filter={filter} dispatch={dispatch} />
          ))}
          {toolbar === undefined && !exporting ? null : (
            <div className="ml-auto flex flex-wrap items-center gap-2">
              <ExportMenu model={model} dispatch={dispatch} />
              <ReportButton model={model} dispatch={dispatch} />
              {toolbar}
            </div>
          )}
        </Toolbar>
      )}
      <BulkParts model={model} dispatch={dispatch} />
      {body}
    </>
  );
}

const ACTION_TEST_IDS: Readonly<Record<string, string>> = {
  viewUpdate: 'view-update',
  viewRename: 'view-rename',
  viewDefault: 'view-default',
  viewDelete: 'view-delete',
};

/** Save as, Publish and Rename of a view. */
function ViewDialog({ model, dispatch }: { readonly model: Model; readonly dispatch: Dispatch }): ReactNode {
  const id = useId();
  const dialog = model.dialog;
  return (
    <Dialog
      open={dialog !== undefined}
      onOpenChange={(open) => {
        if (!open) dispatch('dialogCancel');
      }}
      title={dialog?.title ?? ''}
      footer={
        dialog === undefined ? null : (
          <>
            <Button variant="secondary" onClick={() => dispatch('dialogCancel')}>
              {dialog.cancel}
            </Button>
            <Button testId="view-dialog-submit" disabled={!dialog.canSubmit} onClick={() => dispatch('dialogSubmit')}>
              {dialog.submit}
            </Button>
          </>
        )
      }
    >
      {dialog === undefined ? null : (
        <form
          className="flex flex-col gap-3"
          onSubmit={(event) => {
            event.preventDefault();
            if (dialog.canSubmit) dispatch('dialogSubmit');
          }}
        >
          <div className="flex flex-col gap-1.5">
            <Label htmlFor={`${id}-name`}>{dialog.nameLabel}</Label>
            <Input
              id={`${id}-name`}
              value={dialog.name}
              maxLength={100}
              onChange={(event) => dispatch('dialogName', { value: event.target.value })}
            />
          </div>
          {dialog.default === null ? null : (
            <div className="flex items-center gap-2">
              <Checkbox
                id={`${id}-default`}
                checked={dialog.default.value}
                onCheckedChange={(checked) => dispatch('dialogDefault', { value: checked === true })}
              />
              <Label htmlFor={`${id}-default`} className="normal-case tracking-normal">
                {dialog.default.label}
              </Label>
            </div>
          )}
          {dialog.error === null ? null : <ErrorMessage title={dialog.error.title} detail={dialog.error.detail} />}
        </form>
      )}
    </Dialog>
  );
}

function ViewDeleteDialog({ model, dispatch }: { readonly model: Model; readonly dispatch: Dispatch }): ReactNode {
  const confirm = model.viewDelete;
  const error = confirm?.error ?? null;
  return (
    <AlertDialog
      open={confirm !== undefined}
      onOpenChange={(open) => {
        if (!open) dispatch('cancelViewDelete');
      }}
      title={confirm?.title ?? ''}
      description={confirm?.description ?? ''}
      confirmLabel={confirm?.confirmLabel ?? ''}
      confirmTestId="confirm-dialog-confirm"
      busy={confirm?.busy === true}
      onConfirm={() => dispatch('confirmViewDelete')}
    >
      {error === null ? null : <ErrorMessage title={error.title} detail={error.detail} />}
    </AlertDialog>
  );
}

function ViewsBody({ model, dispatch }: { readonly model: Model; readonly dispatch: Dispatch }): ReactNode {
  return (
    <MoveFrame
      testId="record-list"
      errorTestId="kanban-error"
      model={model}
      error={model.moveError}
      dispatch={dispatch}
    >
      {(drag) => <ViewBody model={model} drag={drag} dispatch={dispatch} />}
    </MoveFrame>
  );
}

function ViewBody({
  model,
  drag,
  dispatch,
}: {
  readonly model: Model;
  readonly drag: boolean;
  readonly dispatch: Dispatch;
}): ReactNode {
  const body = model.body;
  if (body === undefined || body.kind === 'busy') {
    return <Busy text={body?.text ?? model.loadingText ?? ''} />;
  }
  switch (body.kind) {
    case 'unavailable':
      return <EmptyState testId="view-unavailable" icon="triangle-alert" title={body.text} />;
    case 'modeEmpty':
      return <EmptyState testId="mode-empty" icon="info" title={body.text} />;
    case 'empty':
      return <EmptyState title={body.text} />;
    case 'error':
      return <BlockError error={apiErrorOf(body.error)} onRetry={() => dispatch('retryList')} what="collection" />;
    case 'calendar':
      return <CalendarBody body={body} moveLabel={model.moveLabel} drag={drag} dispatch={dispatch} />;
    case 'kanban':
      return (
        <KanbanBody
          body={body}
          moveLabel={model.moveLabel}
          drag={drag}
          pager={pager(model, dispatch, body.pagination)}
          dispatch={dispatch}
        />
      );
    case 'gallery':
      return <GalleryBody body={body} pager={pager(model, dispatch, body.pagination)} />;
    case 'split':
      return <SplitBody body={body} pager={pager(model, dispatch, body.pagination)} dispatch={dispatch} />;
    case 'table':
      return (
        <TableBody
          label={model.title}
          columns={body.columns}
          rows={body.rows}
          actionsLabel={body.actionsLabel}
          fetching={body.fetching}
          numbered
          groups={body.groups}
          groupNotice={body.groupNotice}
          pager={pager(model, dispatch, body.pagination)}
          selection={model.selection}
          dispatch={dispatch}
        />
      );
    default:
      return null;
  }
}

/**
 * The list's density (kn-dev spec ops/ui-ledger R25): the user's own `ui.density`, through the
 * host's port, beside the columns. Without the port there is none.
 */
function DensityPicker(): ReactNode {
  const t = useT();
  const { density } = useBlocks();
  const id = useId();
  if (density === undefined) return null;
  return (
    <div className="flex flex-col gap-1.5">
      <Label htmlFor={id}>{t('blocks.list.density')}</Label>
      <NativeSelect
        id={id}
        testId="list-density"
        value={density.value}
        onChange={(event) => {
          const next = event.target.value;
          if (isDensity(next)) density.choose(next);
        }}
      >
        {DENSITIES.map((value) => (
          <option key={value} value={value}>
            {t(`blocks.list.density.${value}`)}
          </option>
        ))}
      </NativeSelect>
    </div>
  );
}

/** The applied filters as chips (ops/ui-ledger R25), each with its remove button. */
function FilterChips({ model, dispatch }: { readonly model: Model; readonly dispatch: Dispatch }): ReactNode {
  const t = useT();
  const chips = model.chips ?? [];
  if (chips.length === 0) return null;
  return (
    <ul
      data-testid="list-filter-chips"
      aria-label={t('blocks.list.appliedFilters')}
      className="m-0 flex list-none flex-wrap gap-2 p-0"
    >
      {chips.map((chip, index) => (
        <li
          key={chip.key}
          data-testid={`filter-chip-${index}`}
          className="inline-flex h-7 items-center gap-1 rounded-full border border-border bg-surface pr-1 pl-3 text-fg text-xs"
        >
          <span>{chip.label}</span>
          <Button
            variant="ghost"
            size="icon"
            className="size-5"
            testId={`filter-chip-remove-${index}`}
            aria-label={chip.removeLabel}
            onClick={() => dispatch('filterRemoveApplied', { key: chip.key })}
          >
            <Icon name="x" />
          </Button>
        </li>
      ))}
    </ul>
  );
}

/** The list with views (spec p2/28): the view toolbar, the options, the filter builder, the mode's body. */
function ViewsList({ model, dispatch }: { readonly model: Model; readonly dispatch: Dispatch }): ReactNode {
  const t = useT();
  const { toolbar } = useRecordPage();
  const groupId = useId();
  const modeId = useId();
  const views = model.views;
  const summary = (view: { readonly id: string; readonly label: string; readonly isDefault: boolean }) => ({
    id: view.id,
    displayName: view.label,
    isDefault: view.isDefault,
  });
  const shared = (views?.shared ?? []).map(summary);
  const personal = (views?.personal ?? []).map(summary);
  const current = [...shared, ...personal].find((view) => view.id === views?.current) ?? null;
  const actions = views?.actions ?? [];
  const mode = model.mode?.value;
  return (
    <>
      <div className="kn-list-controls contents">
        <Toolbar label={views?.toolbarLabel ?? ''} className="flex flex-wrap items-end gap-2">
          <ViewSelector
            shared={shared}
            personal={personal}
            current={current}
            onSelect={(view) => dispatch('selectView', { view: view?.id ?? null })}
          />
          {actions.length === 0 ? null : (
            <Menu
              items={actions.map((action) => ({
                key: action.value,
                label: action.label,
                testId: ACTION_TEST_IDS[action.value],
                ...(action.tone === undefined ? {} : { tone: action.tone }),
                onSelect: () => dispatch(action.value),
              }))}
              trigger={
                <Button variant="ghost" size="icon" testId="view-actions" aria-label={t('blocks.views.actions')}>
                  <Icon name="ellipsis" />
                </Button>
              }
            />
          )}
          {(views?.save ?? null) === null ? null : (
            <Button variant="secondary" size="sm" testId="save-view-button" onClick={() => dispatch('viewSave')}>
              <Icon name="star" />
              {views?.save}
            </Button>
          )}
          {(views?.publish ?? null) === null ? null : (
            <Button variant="secondary" size="sm" testId="publish-view-button" onClick={() => dispatch('viewPublish')}>
              <Icon name="globe" />
              {views?.publish}
            </Button>
          )}
          <div className="kn-list-options ml-auto flex flex-wrap items-end gap-2">
            {model.group !== undefined ? (
              <div className="flex flex-col gap-1.5">
                <Label htmlFor={groupId}>{model.group.label}</Label>
                <NativeSelect
                  id={groupId}
                  testId="group-by"
                  value={model.group.value}
                  onChange={(event) => dispatch('group', { field: event.target.value })}
                >
                  {model.group.options.map((option) => (
                    <option key={option.value} value={option.value}>
                      {option.label}
                    </option>
                  ))}
                </NativeSelect>
              </div>
            ) : model.modeField !== undefined ? (
              <div className="flex flex-col gap-1.5">
                <Label htmlFor={modeId}>{model.modeField.label}</Label>
                <NativeSelect
                  id={modeId}
                  testId="mode-field"
                  value={model.modeField.value}
                  onChange={(event) => dispatch('modeField', { field: event.target.value })}
                >
                  {model.modeField.options.map((option) => (
                    <option key={option.value} value={option.value}>
                      {option.label}
                    </option>
                  ))}
                </NativeSelect>
              </div>
            ) : null}
            {mode === 'split' ? null : <DensityPicker />}
            {mode === undefined || !isListMode(mode) ? null : (
              <ListModeMenu
                value={mode}
                options={model.mode?.options ?? []}
                onChange={(next) => dispatch('mode', { mode: next })}
              />
            )}
            {model.columnChooser === undefined ? null : (
              <ColumnChooserPanel
                shown={model.columnChooser.shown}
                hidden={model.columnChooser.hidden}
                onChange={(fields) => dispatch('columns', { fields })}
              />
            )}
            <ExportMenu model={model} dispatch={dispatch} />
            <ReportButton model={model} dispatch={dispatch} />
            {toolbar}
          </div>
        </Toolbar>
        <div className="kn-list-filters flex flex-wrap items-start gap-3">
          <Search model={model} dispatch={dispatch} />
          {model.filterBuilder === undefined ? null : (
            <FilterBuilderPanel
              label={model.filterBuilder.label}
              fields={model.filterBuilder.fields}
              rows={model.filterBuilder.rows}
              onAdd={() => dispatch('filterAdd')}
              onRemove={(key) => dispatch('filterRemove', { key })}
              onField={(key, value) => dispatch('filterField', { key, value })}
              onOperator={(key, value) => dispatch('filterOp', { key, value })}
              onText={(key, value) => dispatch('filterValue', { key, value })}
              onRelative={(key, value) => dispatch('filterRelative', { key, value })}
            />
          )}
        </div>
        <FilterChips model={model} dispatch={dispatch} />
      </div>
      {(views?.error ?? null) === null ? null : (
        <p data-testid="views-error" className="m-0 text-muted-fg text-sm">
          {views?.error}
        </p>
      )}
      {model.notice === undefined ? null : (
        <p data-testid="view-unavailable" className="m-0 text-muted-fg text-sm">
          {model.notice}
        </p>
      )}
      <BulkParts model={model} dispatch={dispatch} />
      <ViewsBody model={model} dispatch={dispatch} />
      <ViewDialog model={model} dispatch={dispatch} />
      <ViewDeleteDialog model={model} dispatch={dispatch} />
    </>
  );
}

/**
 * A list with `limit` (kn-dev spec p8/27 R3): a titled section of the first rows, with no
 * toolbar, filters, pager, favorite toggle or row actions, and a "View all" link when the
 * manifest lists the list route.
 */
function LimitedList({ model, dispatch }: { readonly model: Model; readonly dispatch: Dispatch }): ReactNode {
  const list = model.list;
  const rows = model.rows ?? [];
  let body: ReactNode;
  if (list === undefined || list.status === 'loading') {
    body = <Busy text={model.loadingText ?? ''} />;
  } else if (list.status === 'error') {
    body = <BlockError error={apiErrorOf(list.error)} onRetry={() => dispatch('retryList')} what="collection" />;
  } else if (rows.length === 0) {
    body = <EmptyState title={model.emptyText ?? ''} {...hintOf(model)} />;
  } else {
    body = (
      <TableBody
        label={model.title}
        columns={model.columns ?? []}
        rows={rows}
        actionsLabel={model.actionsLabel}
        fetching={list.fetching}
        numbered={false}
        pager={undefined}
        selection={undefined}
        dispatch={dispatch}
      />
    );
  }
  const viewAll = model.viewAll?.link ?? null;
  return (
    <Page testId="record-list" className="kn-record-list">
      <PageHeader
        title={model.title}
        actions={
          viewAll === null ? null : (
            <RouteLink
              route={viewAll.route}
              params={viewAll.params}
              testId="list-view-all"
              className="text-primary text-sm underline-offset-2 hover:underline"
            >
              {model.viewAll?.label}
            </RouteLink>
          )
        }
      />
      {body}
    </Page>
  );
}

/** The hint under an empty list's words (kn-dev spec p11/02 R33). */
function hintOf(model: RenderModelRecordList): { readonly description?: string } {
  return model.emptyHint === undefined ? {} : { description: model.emptyHint };
}

/**
 * The view path's `kn.record-list`. Test ids as the standalone `RecordList`: `record-list`,
 * `data-table`, `row-<i>`, `header-<field>`, `filter-<field>`, `search-input`, `pagination`,
 * `new-button`, `edit-button-<i>`, `delete-button-<i>`, `confirm-dialog-confirm`,
 * `list-misconfigured`, and with views the toolbar's, the modes' and the dialogs'.
 */
export function RecordListNode({ model, dispatch }: ViewComponentProps<RenderModelRecordList>): ReactNode {
  // Kn-dev spec p8/27 R3: a list the caller cannot read draws nothing, and no error.
  if (model?.status === 'hidden') {
    return null;
  }
  if (model === undefined || model.status === 'loading') {
    return (
      <Page testId="record-list" className="kn-record-list" aria-busy="true">
        <VisuallyHidden>{model?.loadingText ?? ''}</VisuallyHidden>
        <Skeleton className="h-8 w-48" />
        <Skeleton className="h-64 w-full" />
      </Page>
    );
  }
  switch (model.status) {
    case 'noUser':
      return (
        <Page testId="record-list" className="kn-record-list">
          <PageHeader title={model.title} />
          <EmptyState title={model.emptyText ?? ''} />
        </Page>
      );
    case 'error':
      return (
        <Page testId="record-list" className="kn-record-list">
          <BlockError error={apiErrorOf(model.error)} onRetry={() => dispatch('$retry')} what="collection" />
        </Page>
      );
    case 'misconfigured':
      return (
        <Page testId="record-list" className="kn-record-list">
          <ErrorMessage testId="list-misconfigured" title={model.errorText ?? ''} />
        </Page>
      );
    default:
      if (model.limit !== undefined) {
        return <LimitedList model={model} dispatch={dispatch} />;
      }
      return (
        <Page testId="record-list" className="kn-record-list">
          <Header model={model} />
          {model.views === undefined ? (
            <PlainList model={model} dispatch={dispatch} />
          ) : (
            <ViewsList model={model} dispatch={dispatch} />
          )}
          <DeleteDialog model={model} dispatch={dispatch} />
        </Page>
      );
  }
}
