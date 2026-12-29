import type { RenderModelRecordHeader } from '@kn/protocol';
import { type CollectionSchemaField, fieldValue, type JsonApiResource } from '@kn/sdk';
import { Avatar, Button, Icon, PageHeader, useT } from '@kn/ui';
import { type ReactNode, useContext, useState } from 'react';
import { type RecordAction, useBlocks } from './context.tsx';
import { ActionButtons, isDataAction } from './DataActions.tsx';
import { FieldValue } from './FieldValue.tsx';
import { displayValue, fieldLabel } from './fields.ts';
import { referenceOf } from './hooks.ts';
import { ModelValue, RecordContext } from './record-page.tsx';
import { iconOf } from './ValueParts.tsx';
import type { ViewComponentProps } from './view-runtime/registry.tsx';

export interface RecordHeaderProps {
  /** Joined by a space into the `h1`; without a value, the display value. */
  readonly titleFields?: readonly string[] | undefined;
  /** A field holding an image URL. */
  readonly avatarField?: string | undefined;
  /** Shown under the title; an empty one drops. */
  readonly metaFields?: readonly string[] | undefined;
  /** A picklist field drawn as a tone badge beside the title (kn-dev spec ops/ui-ledger R22). */
  readonly statusField?: string | undefined;
  /** Up to six fields drawn as a labelled strip under the title; an empty one drops. */
  readonly highlightFields?: readonly string[] | undefined;
  /** Record actions drawn as buttons beside the title; the first is primary. */
  readonly actions?: readonly string[] | undefined;
  readonly testId?: string | undefined;
}

const NO_FIELDS: readonly string[] = [];
const MAX_HIGHLIGHTS = 6;

function isEmpty(value: unknown): boolean {
  return value === null || value === undefined || value === '' || (Array.isArray(value) && value.length === 0);
}

/** One labelled entry of the key fields strip. */
function Highlight({ label, children }: { readonly label: string; readonly children: ReactNode }): ReactNode {
  return (
    <div className="flex min-w-0 flex-col gap-0.5">
      <dt className="font-medium text-muted-fg text-xs">{label}</dt>
      <dd className="m-0 min-w-0 truncate text-fg text-sm">{children}</dd>
    </div>
  );
}

/** The strip of key fields (R22): a description list that wraps, one column per field. */
function Highlights({ children }: { readonly children: ReactNode }): ReactNode {
  return (
    <dl
      data-testid="record-header-highlights"
      className="kn-record-highlights m-0 mt-1 grid grid-cols-2 gap-x-6 gap-y-2 sm:grid-cols-3 lg:flex lg:flex-wrap"
    >
      {children}
    </dl>
  );
}

/**
 * The header's record actions (R22): the keys the host has a dialog for, shown when the action says
 * so for this record; the first is primary. The dialog is the host's, as in the record page's menu.
 */
function HeaderActions({
  keys,
  labels,
  collection,
  record,
}: {
  readonly keys: readonly string[];
  readonly labels?: Readonly<Record<string, string>> | undefined;
  readonly collection: string;
  readonly record: JsonApiResource | undefined;
}): ReactNode {
  const t = useT();
  const { recordActions, permissions } = useBlocks();
  const [open, setOpen] = useState<RecordAction | null>(null);
  if (record === undefined) return null;
  const shown = keys.flatMap((key) => {
    const action = recordActions[key];
    if (action === undefined || action.visible?.({ collection, record, permissions }) === false) {
      return [];
    }
    return [action];
  });
  if (shown.length === 0) return null;
  return (
    <div className="flex flex-wrap items-center gap-2">
      {shown.map((action, index) => (
        <Button
          key={action.key}
          variant={index === 0 ? 'primary' : 'secondary'}
          testId="record-header-action"
          data-key={action.key}
          onClick={() => setOpen(action)}
        >
          {labels?.[action.key] ?? t(action.labelKey)}
        </Button>
      ))}
      {open === null ? null : <open.Dialog collection={collection} record={record} close={() => setOpen(null)} />}
    </div>
  );
}

/** The title row: the `h1` with the status badge beside it (outside the heading), and the header's actions. */
function TitleRow({
  title,
  status,
  actions,
}: {
  readonly title: string;
  readonly status: ReactNode;
  readonly actions: ReactNode;
}): ReactNode {
  return (
    <PageHeader
      title={title}
      badge={
        status === null ? null : (
          <span data-testid="record-header-status" className="inline-flex items-center">
            {status}
          </span>
        )
      }
      {...(actions === null ? {} : { actions })}
    />
  );
}

/**
 * The top of a record page (spec p2/34 R8, kn-dev spec ops/ui-ledger R22): an `h1` from
 * `titleFields` with the `statusField` badge beside it, an avatar, a strip of key fields
 * (`highlightFields`), meta values and the header's record actions. Only fields the caller may see
 * appear (R7). Edit and More actions stay `kn.record-detail`'s.
 */
export function RecordHeader({
  titleFields = NO_FIELDS,
  avatarField,
  metaFields = NO_FIELDS,
  statusField,
  highlightFields = NO_FIELDS,
  actions = NO_FIELDS,
  testId = 'record-header',
}: RecordHeaderProps): ReactNode {
  const context = useContext(RecordContext);
  if (context === null) {
    return null;
  }
  const { collection, fields, record, references, schema } = context;
  const pick = (names: readonly string[]) =>
    names.flatMap((name) => fields.filter((field) => field.name === name && !isEmpty(fieldValue(record, name))));
  const title =
    pick(titleFields)
      .map((field) => String(fieldValue(record, field.name)))
      .join(' ') || displayValue(record, schema);
  const avatar = avatarField === undefined ? [] : pick([avatarField]);
  const meta = pick(metaFields);
  const status = statusField === undefined ? [] : pick([statusField]);
  const highlights = pick(highlightFields.slice(0, MAX_HIGHLIGHTS));
  const value = (field: CollectionSchemaField) => (
    <FieldValue
      field={field}
      value={fieldValue(record, field.name)}
      reference={referenceOf(references, field, record)}
      attributes={record.attributes}
    />
  );
  const headerActions =
    actions.length === 0 ? null : <HeaderActions keys={actions} collection={collection} record={record} />;
  return (
    <div data-testid={testId} className="flex min-w-0 items-start gap-3">
      {avatar.map((field) => (
        <Avatar key={field.name} name={title} src={String(fieldValue(record, field.name))} className="size-12" />
      ))}
      <div className="flex min-w-0 flex-1 flex-col gap-1">
        <TitleRow
          title={title}
          status={status.length === 0 ? null : value(status[0] as CollectionSchemaField)}
          actions={headerActions}
        />
        {highlights.length === 0 ? null : (
          <Highlights>
            {highlights.map((field) => (
              <Highlight key={field.name} label={fieldLabel(field)}>
                {value(field)}
              </Highlight>
            ))}
          </Highlights>
        )}
        {meta.length === 0 ? null : (
          <ul className="m-0 flex list-none flex-wrap gap-x-4 gap-y-1 p-0 text-muted-fg text-sm">
            {meta.map((field) => (
              <li key={field.name}>{value(field)}</li>
            ))}
          </ul>
        )}
      </div>
    </div>
  );
}

/**
 * `kn.record-header` in a view (spec p2/34 R5, kn-dev spec ops/ui-ledger R22): the core's title,
 * status, key fields, meta and actions of the nearest detail's record. An action opens the host's
 * dialog with the record the page read (the record page's own context).
 */
export function RecordHeaderNode({ model, dispatch }: ViewComponentProps<RenderModelRecordHeader>): ReactNode {
  const context = useContext(RecordContext);
  if (model === undefined || model.status !== 'ready') {
    return null;
  }
  const actions = model.actions ?? [];
  // A code-registered action (key and label) opens the host's dialog; a data-defined one
  // (kn-dev spec p8/23) is drawn from the core's item and run by the core (R18, R21).
  const hostActions = actions.filter((item) => !isDataAction(item));
  const dataActions = actions.filter(isDataAction);
  const labels = Object.fromEntries(hostActions.map(({ key, label }) => [key, label]));
  const headerActions =
    actions.length === 0 ? null : (
      <div className="flex flex-wrap items-center gap-2">
        {hostActions.length === 0 ? null : (
          <HeaderActions
            keys={hostActions.map(({ key }) => key)}
            labels={labels}
            collection={context?.collection ?? ''}
            record={context?.record}
          />
        )}
        {dataActions.length === 0 ? null : <ActionButtons items={dataActions} dispatch={dispatch} />}
      </div>
    );
  const badge = model.badge ?? null;
  const highlights = model.highlights ?? [];
  const collectionIcon = iconOf(model);
  return (
    <div data-testid="record-header" className="flex min-w-0 items-start gap-3">
      {model.avatar === null ? null : <Avatar name={model.title} src={model.avatar} className="size-12" />}
      {/* The collection's icon (kn-dev spec p8/14 R10), decorative: the title names the record. */}
      {model.avatar === null && collectionIcon !== undefined ? (
        <Icon name={collectionIcon} className="mt-1.5 size-5 text-muted-fg" />
      ) : null}
      <div className="flex min-w-0 flex-1 flex-col gap-1">
        <TitleRow
          title={model.title}
          status={badge === null ? null : <ModelValue value={badge.value} />}
          actions={headerActions}
        />
        {highlights.length === 0 ? null : (
          <Highlights>
            {highlights.map((entry, index) => (
              // biome-ignore lint/suspicious/noArrayIndexKey: one field may be listed twice (kn-dev spec p8/40 R23)
              <Highlight key={`${index}:${entry.field}`} label={entry.label}>
                <ModelValue value={entry.value} />
              </Highlight>
            ))}
          </Highlights>
        )}
        {model.meta.length === 0 ? null : (
          <ul className="m-0 flex list-none flex-wrap gap-x-4 gap-y-1 p-0 text-muted-fg text-sm">
            {model.meta.map((entry, index) => (
              // biome-ignore lint/suspicious/noArrayIndexKey: one field may be listed twice (kn-dev spec p8/40 R23)
              <li key={`${index}:${entry.field}`}>
                <ModelValue value={entry.value} />
              </li>
            ))}
          </ul>
        )}
      </div>
    </div>
  );
}
