// `kn.config-editor` (spec p2/19 R1–R6, R12): one block for every config type. The type comes from
// the route (`configType`), its display name and read-only capability from the config registry
// (`/api/admin/config/types/{type}`), its list and form from the type's collection schema through
// the generic record blocks. No type has its own page: a new type gets an editor without code.
// Writes go through the generic record API (`/api/{type}`): the server's pipeline authorizes,
// validates and versions each one, and a stale write is a 409 the record form resolves.
// `actions` names record actions (such as kn-dev spec p5/08's `core.connected-apps.*`) shown as
// buttons above an item's form; each one's `visible` hides it, and the server stays the authority.
// `readOnlyFields` names fields the form never holds (a system-maintained id) shown above it.
// `fieldEditors` (1.2.0, kn-dev spec p5/05 C14) maps a field to a component key whose code edits it
// in place of its generic control (`FIELD_EDITORS`); a key without code keeps the generic control.
// Unsaved input is guarded (spec p2/19 R14): while the form holds it, leaving the page for another
// path asks first (Stay or Leave, an alert dialog), and closing or reloading the tab asks the
// browser's question. A save, or a change of query alone, never asks.
import {
  type FieldControlOptions,
  type FieldEditor,
  type RecordAction,
  RecordDetail,
  RecordForm,
  RecordList,
  type RouteNames,
  useBlocks,
} from '@kn/blocks';
import type { ViewComponentProps } from '@kn/blocks/view-runtime';
import { fieldValue } from '@kn/sdk';
import { useApi, useCollectionDefinition, useRecord } from '@kn/sdk/react';
import { AlertDialog, Button, ErrorMessage, Skeleton, useT } from '@kn/ui';
import { useQuery } from '@tanstack/react-query';
import { type ReactNode, type RefObject, useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { useBlocker } from 'react-router';
import { ConfigHistory } from './ConfigHistory.tsx';
import { FIELD_EDITORS } from './fieldEditors.ts';

interface ConfigType {
  readonly attributes: {
    readonly name: string;
    readonly displayName?: string | null;
    readonly readOnly?: boolean;
  };
}

const text = (value: unknown): string | undefined => (typeof value === 'string' && value !== '' ? value : undefined);
const NO_ACTIONS: readonly string[] = [];
/** A read-only field's value as text: these are ids and names, never a formatted value. */
const shownValue = (value: unknown): string =>
  typeof value === 'string' || typeof value === 'number' || typeof value === 'boolean' ? String(value) : '';
/** `fieldEditors`' entries whose key has code, as the record form's field options. */
function editorsOf(value: unknown): FieldControlOptions | undefined {
  if (typeof value !== 'object' || value === null || Array.isArray(value)) return undefined;
  const options: Record<string, { readonly editor: FieldEditor }> = {};
  for (const [field, key] of Object.entries(value)) {
    const editor = typeof key === 'string' ? FIELD_EDITORS[key] : undefined;
    if (editor !== undefined) options[field] = { editor };
  }
  return Object.keys(options).length === 0 ? undefined : options;
}
const keys = (value: unknown): readonly string[] =>
  Array.isArray(value) ? value.filter((item): item is string => typeof item === 'string' && item !== '') : NO_ACTIONS;

export function ConfigEditor({ props }: ViewComponentProps): ReactNode {
  const t = useT();
  const api = useApi();
  const configType = text(props.configType);
  const id = text(props.id);
  const creating = props.mode === 'new';
  const actions = keys(props.actions);
  const readOnlyFields = keys(props.readOnlyFields);
  const fieldControls = useMemo(() => editorsOf(props.fieldEditors), [props.fieldEditors]);
  const listRoute = text(props.listRoute) ?? '';
  const routes: RouteNames = {
    list: listRoute,
    detail: text(props.recordRoute) ?? listRoute,
    new: text(props.newRoute),
    edit: text(props.recordRoute),
  };
  const type = useQuery({
    queryKey: ['config-type', configType],
    enabled: configType !== undefined,
    queryFn: async ({ signal }) =>
      (
        await api.get<{ readonly data: ConfigType }>(
          `/api/admin/config/types/${encodeURIComponent(configType ?? '')}`,
          { signal },
        )
      ).data.data,
  });
  if (configType === undefined) {
    return <ErrorMessage title={t('core.config.noType')} testId="error-message" />;
  }
  return (
    <div data-testid="config-editor" data-config-type={configType} className="flex flex-col gap-4">
      {type.isPending ? <Skeleton /> : null}
      {type.isError ? (
        <ErrorMessage title={t('core.config.typeError')} onRetry={() => void type.refetch()} testId="error-message" />
      ) : null}
      {type.data === undefined ? null : (
        <Editor
          configType={configType}
          title={type.data.attributes.displayName ?? configType}
          readOnly={type.data.attributes.readOnly === true}
          id={id}
          creating={creating}
          routes={routes}
          actions={actions}
          readOnlyFields={readOnlyFields}
          fieldControls={fieldControls}
        />
      )}
    </div>
  );
}

interface EditorProps {
  readonly configType: string;
  readonly title: string;
  readonly readOnly: boolean;
  readonly id: string | undefined;
  readonly creating: boolean;
  readonly routes: RouteNames;
  readonly actions: readonly string[];
  readonly readOnlyFields: readonly string[];
  readonly fieldControls: FieldControlOptions | undefined;
}

function Editor({
  configType,
  title,
  readOnly,
  id,
  creating,
  routes,
  actions,
  readOnlyFields,
  fieldControls,
}: EditorProps): ReactNode {
  if (id === undefined && !creating) {
    return (
      <div data-testid="config-list">
        <RecordList
          collection={configType}
          title={title}
          routes={readOnly ? { list: routes.list, detail: routes.detail } : routes}
          rowActions={readOnly ? [] : ['edit', 'delete']}
        />
      </div>
    );
  }
  return (
    <>
      {id === undefined || (actions.length === 0 && readOnlyFields.length === 0) ? null : (
        <ConfigItemHeader configType={configType} id={id} actions={actions} readOnlyFields={readOnlyFields} />
      )}
      <div data-testid="config-form">
        {readOnly && id !== undefined ? (
          <RecordDetail collection={configType} id={id} routes={routes} actions={[]} />
        ) : (
          <GuardedForm configType={configType} id={id} routes={routes} fieldControls={fieldControls} />
        )}
      </div>
      {id === undefined ? null : <ConfigHistory configType={configType} id={id} readOnly={readOnly} />}
    </>
  );
}

/** The record form, with the unsaved-input guard mounted only while it holds unsaved input (R14). */
function GuardedForm({
  configType,
  id,
  routes,
  fieldControls,
}: {
  readonly configType: string;
  readonly id: string | undefined;
  readonly routes: RouteNames;
  readonly fieldControls: FieldControlOptions | undefined;
}): ReactNode {
  // The ref answers the blocker at navigation time: a save reports clean before it navigates.
  const unsaved = useRef(false);
  const [dirty, setDirty] = useState(false);
  const onDirtyChange = useCallback((value: boolean) => {
    unsaved.current = value;
    setDirty(value);
  }, []);
  return (
    <>
      <RecordForm
        collection={configType}
        id={id}
        routes={routes}
        fieldControls={fieldControls}
        onDirtyChange={onDirtyChange}
      />
      {dirty ? <UnsavedGuard unsaved={unsaved} /> : null}
    </>
  );
}

/** Asks before leaving unsaved input: another path in the app, or the tab itself. */
function UnsavedGuard({ unsaved }: { readonly unsaved: RefObject<boolean> }): ReactNode {
  const t = useT();
  const blocker = useBlocker(
    ({ currentLocation, nextLocation }) => unsaved.current && currentLocation.pathname !== nextLocation.pathname,
  );
  useEffect(() => {
    const onUnload = (event: BeforeUnloadEvent) => event.preventDefault();
    window.addEventListener('beforeunload', onUnload);
    return () => window.removeEventListener('beforeunload', onUnload);
  }, []);
  return (
    <AlertDialog
      open={blocker.state === 'blocked'}
      onOpenChange={(open) => {
        if (!open) {
          blocker.reset?.();
        }
      }}
      title={t('core.config.unsavedTitle')}
      description={t('core.config.unsavedDescription')}
      confirmLabel={t('core.config.leave')}
      cancelLabel={t('core.config.stay')}
      tone="danger"
      onConfirm={() => blocker.proceed?.()}
      testId="config-unsaved-dialog"
      confirmTestId="config-unsaved-leave"
    />
  );
}

/**
 * Above an item's form: its `readOnlyFields` (fields the form never holds, such as a
 * system-maintained id) as text, and the record actions the blocks provider has as buttons,
 * one dialog open at a time.
 */
function ConfigItemHeader({
  configType,
  id,
  actions,
  readOnlyFields,
}: {
  readonly configType: string;
  readonly id: string;
  readonly actions: readonly string[];
  readonly readOnlyFields: readonly string[];
}): ReactNode {
  const t = useT();
  const { recordActions, permissions } = useBlocks();
  const item = useRecord(configType, id);
  const schema = useCollectionDefinition(configType, { enabled: readOnlyFields.length > 0 });
  const [open, setOpen] = useState<RecordAction | null>(null);
  const record = item.data?.record;
  if (record === undefined) {
    return null;
  }
  const shown = actions.flatMap((key) => {
    const action = recordActions[key];
    return action === undefined || action.visible?.({ collection: configType, record, permissions }) === false
      ? []
      : [action];
  });
  const fields = (schema.data?.fields ?? []).filter((field) => readOnlyFields.includes(field.name));
  const Dialog = open?.Dialog;
  return (
    <>
      {fields.length === 0 ? null : (
        <dl className="grid grid-cols-[max-content_1fr] gap-x-4 gap-y-1 text-sm" data-testid="config-read-only-fields">
          {fields.map((field) => (
            <div key={field.name} className="contents">
              <dt className="text-muted-fg">{field.displayName ?? field.name}</dt>
              <dd className="font-mono" data-testid={`config-field-${field.name}`}>
                {shownValue(fieldValue(record, field.name))}
              </dd>
            </div>
          ))}
        </dl>
      )}
      {shown.length === 0 ? null : (
        <div className="flex flex-wrap gap-2" data-testid="config-record-actions">
          {shown.map((action) => (
            <Button
              key={action.key}
              variant="secondary"
              onClick={() => setOpen(action)}
              testId={`record-action-${action.key}`}
            >
              {t(action.labelKey)}
            </Button>
          ))}
        </div>
      )}
      {Dialog === undefined ? null : <Dialog collection={configType} record={record} close={() => setOpen(null)} />}
    </>
  );
}
