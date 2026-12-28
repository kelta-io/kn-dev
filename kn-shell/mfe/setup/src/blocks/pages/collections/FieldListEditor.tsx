// `kn.field-list-editor` (spec p2/41, was the collection detail's fields, the field dialog, picklist
// values and the shared formula editor with samples; spec p1/11 → Collection detail, R19, C13). In
// record mode (`id`, bound to the route's collection id) it lists the collection's fields, audit
// fields marked "System" and read-only, with add, edit and delete over `POST` / `PATCH /api/fields`
// (spec 07) and the confirmation flow, and, with `rules`, its validation rules beside them. On a wide
// window the form is a panel beside the list, on a narrow one a dialog; `?field=<name>` names the
// chosen field, and a handle reorders (kn-dev spec p8/36 R16-R20). In draft
// mode (`mode: draft`, inside `kn.collection-wizard`) it edits the wizard draft's fields: nothing is written
// until the wizard's submit action runs. Formula checks call p2/16's check API from the dialog, as
// before; the block runs no second validator.
import { RouteLink } from '@kn/blocks';
import type { ViewComponentProps } from '@kn/blocks/view-runtime';
import {
  type ApiError,
  classifyError,
  fetchAllPages,
  fieldErrors,
  filterParam,
  isApiError,
  type JsonApiResource,
  recordPath,
  resourceBody,
  sortParam,
} from '@kn/sdk';
import { recordKeys, useApi, useDeleteRecord, useFieldTypes, useRecord } from '@kn/sdk/react';
import { usePermissions } from '@kn/shell-api';
import { Button, ErrorMessage, Icon, Section, Skeleton, TabList, TabsPanel, tabLinkClass, useT } from '@kn/ui';
import { useQuery, useQueryClient } from '@tanstack/react-query';
import { type ReactNode, useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react';
import { useSearchParams } from 'react-router';
import { COLLECTIONS } from '../../../api.ts';
import { FieldDialog, FieldForm } from '../../../core/FieldDialog.tsx';
import {
  autoNumberOf,
  conditionOf,
  displayFor,
  EMPTY_FIELD,
  type FieldDraft,
  type FieldDraftErrors,
  type FieldDraftKey,
  formulaOf,
  isDerivedType,
  picklistOf,
  rollupOf,
  toDraft,
  typeLabel,
} from '../../../core/fields.ts';
import { useWide } from '../../../core/useWide.ts';
import { ValidationRules } from '../../../core/ValidationRules.tsx';
import { PrivilegedConfirm } from '../confirm.tsx';
import { text } from '../props.ts';
import { useWizard } from '../wizard/context.tsx';
import { FieldsTable } from './FieldsTable.tsx';
import { orderChanges, writeOrder } from './reorder.ts';
import { type Discard, useDiscard } from './useDiscard.tsx';

/** A `fields` attribute by the dialog input it belongs to (`fieldType` is the draft's `type`, spec p2/40). */
const DRAFT_KEYS: Readonly<Record<string, FieldDraftKey>> = {
  name: 'name',
  displayName: 'displayName',
  fieldType: 'type',
  required: 'required',
  referenceTarget: 'referenceTarget',
  picklist: 'picklist',
  formula: 'formula',
  rollup: 'rollup',
  autoNumber: 'autoNumber',
  applicableWhen: 'applicableWhen',
  display: 'display',
};

interface FieldEditor {
  readonly key: number;
  /** A new field; else the address names the one being edited. */
  readonly adding: boolean;
  readonly errors: Partial<Record<FieldDraftKey, string>>;
  readonly summary: readonly string[];
  readonly busy: boolean;
}

const CLOSED: FieldEditor = { key: 0, adding: false, errors: {}, summary: [], busy: false };

/** A refused field write: messages at their dialog inputs, the rest in its summary. */
export function fieldWriteErrors(error: ApiError, fallback: string): Pick<FieldEditor, 'errors' | 'summary'> {
  const { fields, summary } = fieldErrors(error);
  const errors: Partial<Record<FieldDraftKey, string>> = {};
  const rest = [...summary];
  for (const [key, messages] of Object.entries(fields)) {
    const draftKey = Object.hasOwn(DRAFT_KEYS, key) ? DRAFT_KEYS[key] : undefined;
    if (draftKey === undefined) {
      rest.push(...messages);
    } else {
      errors[draftKey] = messages.join(' ');
    }
  }
  return { errors, summary: rest.length === 0 && Object.keys(errors).length === 0 ? [error.detail ?? fallback] : rest };
}

/** The attributes of a rollup or auto-number type (spec p2/27). */
function configurationOf(draft: FieldDraft): Readonly<Record<string, unknown>> {
  const rollup = rollupOf(draft);
  const autoNumber = autoNumberOf(draft);
  return { ...(rollup === undefined ? {} : { rollup }), ...(autoNumber === undefined ? {} : { autoNumber }) };
}

/** The condition only when it changed: a cleared one is `null` (kn-dev spec p8/13). */
function conditionChange(
  draft: FieldDraft,
  stored: FieldDraft,
  types: Parameters<typeof conditionOf>[1],
): Readonly<Record<string, unknown>> {
  const next = conditionOf(draft, types);
  const before = stored.applicableWhen?.trim() ?? '';
  return (next ?? '') === before ? {} : { applicableWhen: next ?? null };
}

/** The display only when it changed: a cleared one is `null` (kn-dev spec p8/14 R17). */
function displayChange(
  draft: FieldDraft,
  stored: FieldDraft,
  types: Parameters<typeof displayFor>[1],
): Readonly<Record<string, unknown>> {
  const next = displayFor(draft, types) ?? null;
  return JSON.stringify(next) === JSON.stringify(stored.display ?? null) ? {} : { display: next };
}

function useCollectionFields(collectionId: string) {
  const client = useApi();
  return useQuery({
    queryKey: [...recordKeys.collection(client.slug, 'fields'), 'list', 'all-pages', collectionId],
    queryFn: ({ signal }) =>
      fetchAllPages<JsonApiResource>(
        client,
        '/api/fields',
        [filterParam('collectionId', 'eq', collectionId), sortParam('fieldOrder')],
        { signal },
      ),
  });
}

const FIELD_PARAM = 'field';

function RecordFields({
  collectionId,
  collectionName,
  discard,
}: {
  readonly collectionId: string;
  readonly collectionName: string;
  readonly discard: Discard;
}): ReactNode {
  const t = useT();
  const client = useApi();
  const queries = useQueryClient();
  const types = useFieldTypes();
  const wide = useWide();
  const permissions = usePermissions();
  const mayMove = permissions.objectPermissions.fields?.canEdit !== false;
  const fields = useCollectionFields(collectionId);
  const fieldDrafts = useMemo(() => (fields.data ?? []).map(toDraft), [fields.data]);
  const deleteField = useDeleteRecord('fields');
  const [editor, setEditor] = useState<FieldEditor>(CLOSED);
  const [deleting, setDeleting] = useState<JsonApiResource | null>(null);
  const [order, setOrder] = useState<readonly JsonApiResource[] | null>(null);
  const [orderError, setOrderError] = useState<string | null>(null);
  const [said, setSaid] = useState('');
  const [search, setSearch] = useSearchParams();
  const panel = useRef<HTMLElement>(null);
  const opener = useRef<HTMLElement | null>(null);
  const kept = useRef<FieldDraft | undefined>(undefined);
  // A choice or a save moves focus to the panel in the commit that shows it, so it never takes focus
  // from an input the user has already reached.
  const focusPanel = useRef(false);
  useLayoutEffect(() => {
    if (focusPanel.current) {
      focusPanel.current = false;
      panel.current?.focus();
    }
  });

  // The address holds the chosen field (R18); an unknown name or an audit field is ignored.
  const named = search.get(FIELD_PARAM);
  const chosen = editor.adding
    ? null
    : ((fields.data ?? []).find(
        (field) => field.attributes.name === named && field.attributes.systemMaintained !== true,
      ) ?? null);
  const open = editor.adding || chosen !== null;
  const initial = useMemo(() => (chosen === null ? EMPTY_FIELD : toDraft(chosen)), [chosen]);

  const { setChanged, guard } = discard;
  const onDraft = useCallback(
    (draft: FieldDraft, changed: boolean) => {
      kept.current = changed ? draft : undefined;
      setChanged(changed);
    },
    [setChanged],
  );
  const reset = useCallback(() => {
    kept.current = undefined;
    setChanged(false);
  }, [setChanged]);
  useEffect(() => reset, [reset]);

  const refresh = async (): Promise<void> => {
    await Promise.all([
      queries.invalidateQueries({ queryKey: recordKeys.collection(client.slug, 'fields') }),
      queries.invalidateQueries({ queryKey: recordKeys.schema(client.slug, collectionName) }),
    ]);
  };
  /** Shows `name` in the editor, a new field for `null`, nothing for `undefined`. */
  const show = (name: string | null | undefined): void => {
    reset();
    setEditor((current) => ({ ...CLOSED, key: current.key + 1, adding: name === null }));
    setSearch(
      (current) => {
        const next = new URLSearchParams(current);
        if (typeof name === 'string') next.set(FIELD_PARAM, name);
        else next.delete(FIELD_PARAM);
        return next;
      },
      { replace: true },
    );
  };
  const choose = (field: JsonApiResource | null): void => {
    const from = document.activeElement;
    guard(() => {
      opener.current = from instanceof HTMLElement ? from : null;
      setSaid('');
      show(field === null ? null : toDraft(field).name);
      focusPanel.current = wide;
    });
  };
  const close = (): void => {
    show(undefined);
    opener.current?.focus();
  };

  const move = async (next: readonly JsonApiResource[]): Promise<void> => {
    setOrder(next);
    setOrderError(null);
    try {
      await writeOrder(client, orderChanges(fields.data ?? [], next));
    } catch (error) {
      setOrder(null);
      setOrderError((isApiError(error) ? error.detail : null) ?? t('core.field.moveFailed'));
    }
    await refresh();
    setOrder(null);
  };

  const save = async (draft: FieldDraft): Promise<void> => {
    setEditor((current) => ({ ...current, busy: true }));
    try {
      if (chosen === null) {
        await client.post(
          '/api/fields',
          resourceBody('fields', {
            attributes: {
              name: draft.name,
              displayName: draft.displayName.trim(),
              fieldType: draft.type,
              required: isDerivedType(types.data, draft.type) ? false : draft.required,
              ...(formulaOf(draft, types.data) === undefined ? {} : { formula: formulaOf(draft, types.data) }),
              ...configurationOf(draft),
              ...(picklistOf(draft, types.data) === undefined ? {} : { picklist: picklistOf(draft, types.data) }),
              ...(draft.referenceTarget === '' ? {} : { referenceTarget: draft.referenceTarget }),
              ...(conditionOf(draft, types.data) === undefined
                ? {}
                : { applicableWhen: conditionOf(draft, types.data) }),
              ...(displayFor(draft, types.data) === undefined ? {} : { display: displayFor(draft, types.data) }),
            },
            // The field's collection is a reference: a relationship (spec p2/40 D6).
            relationships: { collectionId: { type: COLLECTIONS, id: collectionId } },
          }),
        );
      } else {
        await client.patch(
          recordPath('fields', chosen.id),
          resourceBody(
            'fields',
            {
              attributes: {
                displayName: draft.displayName.trim(),
                required: isDerivedType(types.data, draft.type) ? false : draft.required,
                ...(formulaOf(draft, types.data) === undefined ? {} : { formula: formulaOf(draft, types.data) }),
                ...configurationOf(draft),
                ...(picklistOf(draft, types.data) === undefined ? {} : { picklist: picklistOf(draft, types.data) }),
                ...conditionChange(draft, toDraft(chosen), types.data),
                ...displayChange(draft, toDraft(chosen), types.data),
              },
            },
            chosen.id,
          ),
        );
      }
      await refresh();
      if (wide) {
        // The field stays chosen, with its stored values (R17).
        show(draft.name);
        setSaid(t('core.field.saved'));
        focusPanel.current = true;
      } else {
        show(undefined);
      }
    } catch (error) {
      const found = isApiError(error)
        ? fieldWriteErrors(error, t('core.field.failed'))
        : { errors: {}, summary: [t('core.field.failed')] };
      setEditor((current) => ({ ...current, ...found, busy: false }));
    }
  };

  let body: ReactNode;
  if (fields.isPending) {
    body = (
      <div aria-busy="true">
        <Skeleton className="h-32 w-full" />
      </div>
    );
  } else if (fields.isError) {
    body = (
      <ErrorMessage
        detail={isApiError(fields.error) ? fields.error.detail : null}
        requestId={isApiError(fields.error) ? fields.error.requestId : null}
        onRetry={() => void fields.refetch()}
        retryLabel={t('ui.error.retry')}
      />
    );
  } else {
    body = (
      <FieldsTable
        fields={order ?? fields.data}
        types={types.data}
        chosen={chosen?.id ?? null}
        mayMove={mayMove}
        busy={order !== null}
        onChoose={choose}
        onDelete={setDeleting}
        onMove={(next) => void move(next)}
      />
    );
  }

  const form = {
    mode: chosen === null ? ('create' as const) : ('edit' as const),
    initial,
    kept: kept.current,
    types: types.data,
    collectionId,
    fields: fieldDrafts,
    ...(chosen === null ? {} : { fieldId: chosen.id }),
    errors: editor.errors,
    summary: editor.summary,
    busy: editor.busy,
    onDraft,
    onSubmit: (draft: FieldDraft) => void save(draft),
  };
  const formKey = `${editor.key}:${chosen?.id ?? ''}`;
  const list = (
    <Section
      title={t('core.collection.fields')}
      actions={
        <Button variant="secondary" size="sm" testId="add-field-button" onClick={() => choose(null)}>
          <Icon name="plus" />
          {t('core.wizard.addField')}
        </Button>
      }
    >
      {orderError === null ? null : <ErrorMessage title={t('core.field.moveFailed')} detail={orderError} />}
      {body}
      <PrivilegedConfirm
        open={deleting !== null}
        onOpenChange={(isOpen) => {
          if (!isOpen) {
            setDeleting(null);
          }
        }}
        title={t('core.field.deleteTitle')}
        description={t('core.field.deleteDescription', {
          name: deleting === null ? '' : toDraft(deleting).displayName,
        })}
        target={deleting === null ? '' : `${toDraft(deleting).displayName} (${toDraft(deleting).name})`}
        onConfirm={async (force) => {
          if (deleting !== null) {
            await deleteField.mutateAsync({ id: deleting.id, confirmDestructive: force });
          }
        }}
        onDone={() => {
          if (deleting?.id === chosen?.id) show(undefined);
          void refresh();
        }}
      />
    </Section>
  );
  if (!wide) {
    return (
      <>
        {list}
        <FieldDialog key={formKey} {...form} open={open} onOpenChange={(isOpen) => (isOpen ? undefined : close())} />
      </>
    );
  }
  return (
    <div className="grid grid-cols-[minmax(0,3fr)_minmax(20rem,2fr)] items-start gap-6">
      {list}
      <section
        ref={panel}
        tabIndex={-1}
        aria-labelledby="field-panel-title"
        data-testid={open ? 'field-dialog' : 'field-panel-empty'}
        className="kn-frame-sticky sticky max-h-[calc(100dvh-var(--kn-frame-top,0px)-1.5rem)] overflow-y-auto rounded-lg border border-border bg-bg p-4 outline-none"
      >
        <h2 id="field-panel-title" className="mb-3 font-semibold text-sm">
          {t(open ? (chosen === null ? 'core.field.addTitle' : 'core.field.editTitle') : 'core.field.editTitle')}
        </h2>
        <p role="status" className={said === '' ? 'sr-only' : 'mb-3 text-muted-fg text-xs'}>
          {said}
        </p>
        {open ? (
          <FieldForm key={formKey} {...form} onCancel={close} />
        ) : (
          <p className="text-muted-fg text-sm">{t('core.field.choose')}</p>
        )}
      </section>
    </div>
  );
}

/** The record mode: one saved collection's fields, its rules when `rules` is true, links to its page, form and assignments. */
function RecordMode({
  id,
  rules,
  pageRoute,
  formRoute,
  pagesRoute,
}: {
  readonly id: string;
  readonly rules: boolean;
  readonly pageRoute: string | null;
  readonly formRoute: string | null;
  readonly pagesRoute: string | null;
}): ReactNode {
  const t = useT();
  const collection = useRecord(COLLECTIONS, id);
  const [tab, setTab] = useState('fields');
  const discard = useDiscard();
  if (collection.isPending) {
    return (
      <div data-testid="collection-detail-page" aria-busy="true">
        <Skeleton className="h-48 w-full" />
      </div>
    );
  }
  if (collection.isError) {
    // A missing or forbidden collection is the page's to report (`kn.collection-header` or
    // `kn.record-detail` above it shows the fallback), so the screen says it once.
    const kind = classifyError(collection.error);
    if (kind === 'not-found' || kind === 'forbidden') {
      return null;
    }
    return (
      <div data-testid="collection-detail-page">
        <ErrorMessage
          detail={isApiError(collection.error) ? collection.error.detail : null}
          requestId={isApiError(collection.error) ? collection.error.requestId : null}
          onRetry={() => void collection.refetch()}
          retryLabel={t('ui.error.retry')}
        />
      </div>
    );
  }
  const name = text(collection.data.record.attributes.name) ?? id;
  const links = [
    { route: pageRoute, label: t('core.collection.recordPage'), testId: 'field-page-link' },
    { route: formRoute, label: t('core.collection.recordForm'), testId: 'field-form-link' },
    { route: pagesRoute, label: t('core.collection.pages'), testId: 'field-pages-link' },
  ].flatMap(({ route, ...link }) => (route === null ? [] : [{ ...link, route }]));
  return (
    <div data-testid="collection-detail-page" className="flex flex-col gap-4">
      {rules || links.length > 0 ? (
        <TabList
          value={tab}
          onValueChange={(next) => discard.guard(() => setTab(next))}
          label={t('core.collection.sections')}
          tabs={[
            { value: 'fields', label: t('core.collection.fields') },
            ...(rules ? [{ value: 'rules', label: t('core.rule.title') }] : []),
          ]}
          links={
            links.length === 0
              ? undefined
              : links.map((link) => (
                  <RouteLink
                    key={link.testId}
                    route={link.route}
                    params={{ id }}
                    testId={link.testId}
                    className={tabLinkClass}
                  >
                    {link.label}
                  </RouteLink>
                ))
          }
        >
          <TabsPanel value="fields">
            <RecordFields collectionId={id} collectionName={name} discard={discard} />
          </TabsPanel>
          {rules ? (
            <TabsPanel value="rules">
              <ValidationRules collectionId={id} collectionName={name} />
            </TabsPanel>
          ) : null}
        </TabList>
      ) : (
        <RecordFields collectionId={id} collectionName={name} discard={discard} />
      )}
      {discard.dialog}
    </div>
  );
}

interface DraftDialog {
  readonly key: number;
  readonly open: boolean;
  /** The row being edited, or null for a new field. */
  readonly index: number | null;
}

/** The templates a draft starts from; only a custom start exists today. */
const TEMPLATES = ['custom'] as const;

/** The draft mode: the wizard draft's fields, with the template choice. */
function DraftMode(): ReactNode {
  const t = useT();
  const wizard = useWizard();
  const types = useFieldTypes();
  const [dialog, setDialog] = useState<DraftDialog>({ key: 0, open: false, index: null });
  if (wizard === null) {
    return null;
  }
  const { fields, errors, template } = wizard.draft;
  const openDialog = (index: number | null): void =>
    setDialog((current) => ({ key: current.key + 1, open: true, index }));
  const saveField = (draft: FieldDraft): void => {
    const index = dialog.index;
    wizard.update((current) => {
      const rows = current.errors.rows;
      const { [index ?? -1]: _cleared, ...rest } = rows;
      return {
        ...current,
        fields: index === null ? [...current.fields, draft] : current.fields.map((f, i) => (i === index ? draft : f)),
        errors: index === null ? current.errors : { ...current.errors, rows: rest },
      };
    });
    setDialog((current) => ({ ...current, open: false }));
  };
  const removeField = (index: number): void =>
    // Row errors are positional: they no longer describe the rows after the removed one.
    wizard.update((current) => ({
      ...current,
      fields: current.fields.filter((_, i) => i !== index),
      errors: { ...current.errors, rows: {} },
    }));
  const uniqueName = (draft: FieldDraft): FieldDraftErrors =>
    fields.some((field, i) => i !== dialog.index && field.name === draft.name)
      ? { name: 'core.field.error.duplicate' }
      : {};
  const editing = dialog.index === null ? undefined : fields[dialog.index];
  return (
    <div className="flex flex-col gap-4">
      <fieldset className="flex flex-wrap gap-2">
        <legend className="mb-2 font-medium text-sm">{t('core.wizard.template')}</legend>
        {TEMPLATES.map((key) => (
          <Button
            key={key}
            variant={template === key ? 'primary' : 'secondary'}
            aria-pressed={template === key}
            testId={`wizard-template-${key}`}
            onClick={() => wizard.update((current) => ({ ...current, template: key }))}
          >
            {t(`core.wizard.template.${key}`)}
          </Button>
        ))}
      </fieldset>
      <div>
        <Button variant="secondary" testId="wizard-add-field-button" onClick={() => openDialog(null)}>
          {t('core.wizard.addField')}
        </Button>
      </div>
      {fields.length === 0 ? (
        <p data-testid="wizard-no-fields" className="text-muted-fg text-sm">
          {t('core.wizard.noFields')}
        </p>
      ) : (
        <table data-testid="wizard-fields-table" className="w-full text-left text-sm">
          <thead className="text-muted-fg">
            <tr>
              <th className="py-2 pr-4 font-medium">{t('core.field.name')}</th>
              <th className="py-2 pr-4 font-medium">{t('core.field.displayName')}</th>
              <th className="py-2 pr-4 font-medium">{t('core.field.type')}</th>
              <th className="py-2 pr-4 font-medium">{t('core.field.required')}</th>
              <th className="py-2 font-medium">
                <span className="sr-only">{t('core.field.actions')}</span>
              </th>
            </tr>
          </thead>
          <tbody>
            {fields.map((field, index) => (
              <tr key={field.name} data-testid={`wizard-field-row-${index}`} className="border-border border-t">
                <td className="py-2 pr-4 font-mono">{field.name}</td>
                <td className="py-2 pr-4">
                  {field.displayName}
                  {errors.rows[index] === undefined ? null : (
                    <p role="alert" className="text-danger text-xs">
                      {errors.rows[index]}
                    </p>
                  )}
                </td>
                <td className="py-2 pr-4">{typeLabel(types.data, field.type)}</td>
                <td className="py-2 pr-4">{t(field.required ? 'core.field.yes' : 'core.field.no')}</td>
                <td className="flex justify-end gap-1 py-2">
                  <Button
                    variant="ghost"
                    size="sm"
                    testId={`wizard-edit-field-${index}`}
                    aria-label={t('core.field.editNamed', { name: field.name })}
                    onClick={() => openDialog(index)}
                  >
                    {t('core.field.edit')}
                  </Button>
                  <Button
                    variant="ghost"
                    size="sm"
                    testId={`wizard-remove-field-${index}`}
                    aria-label={t('core.field.removeNamed', { name: field.name })}
                    onClick={() => removeField(index)}
                  >
                    {t('core.field.remove')}
                  </Button>
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      )}
      <FieldDialog
        key={dialog.key}
        open={dialog.open}
        onOpenChange={(open) => setDialog((current) => ({ ...current, open }))}
        mode={editing === undefined ? 'create' : 'edit'}
        locked={false}
        initial={editing ?? EMPTY_FIELD}
        types={types.data}
        fields={fields}
        check={uniqueName}
        onSubmit={saveField}
      />
    </div>
  );
}

export function FieldListEditor({ props }: ViewComponentProps): ReactNode {
  const id = text(props.id);
  if (props.mode === 'draft') {
    return <DraftMode />;
  }
  return id === null ? null : (
    <RecordMode
      id={id}
      rules={props.rules === true}
      pageRoute={text(props.pageRoute)}
      formRoute={text(props.formRoute)}
      pagesRoute={text(props.pagesRoute)}
    />
  );
}
