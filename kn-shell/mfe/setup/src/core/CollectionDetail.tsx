// The collection detail (`core.collection-detail`; spec p1/11 → Collection detail, R19, C13): the
// collection's title, API name, status and description; Edit (`core.collections.edit`) and Delete
// (the confirmation flow); its fields, audit fields marked "System" and read-only; the field
// dialog over `POST` / `PATCH /api/fields` (spec 07), and field delete with the confirmation flow.
import { ConfirmDialog, RouteLink, useBlocks } from '@kn/blocks';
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
import { type PageProps, useMessages, useNavigation, useRouteTable } from '@kn/shell-api';
import {
  Badge,
  Button,
  buttonVariants,
  ErrorMessage,
  Icon,
  Page,
  PageHeader,
  Section,
  Skeleton,
  Tabs,
  TabsPanel,
  useT,
} from '@kn/ui';
import { useQuery, useQueryClient } from '@tanstack/react-query';
import { type ReactNode, useMemo, useState } from 'react';
import { SETUP_MESSAGES } from '../messages.ts';
import { Misconfigured, text } from '../parts.tsx';
import { FieldDialog } from './FieldDialog.tsx';
import {
  autoNumberOf,
  EMPTY_FIELD,
  type FieldDraft,
  type FieldDraftKey,
  formulaOf,
  isDerivedType,
  picklistOf,
  rollupOf,
  toDraft,
  typeLabel,
} from './fields.ts';
import { ValidationRules } from './ValidationRules.tsx';

const LIST_ROUTE = 'core.collections';
const EDIT_ROUTE = 'core.collections.edit';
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
};

interface FieldEditor {
  readonly key: number;
  readonly open: boolean;
  readonly field: JsonApiResource | null;
  readonly errors: Partial<Record<FieldDraftKey, string>>;
  readonly summary: readonly string[];
  readonly busy: boolean;
}

const CLOSED: FieldEditor = { key: 0, open: false, field: null, errors: {}, summary: [], busy: false };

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

function Fields({
  collectionId,
  collectionName,
}: {
  readonly collectionId: string;
  readonly collectionName: string;
}): ReactNode {
  const t = useT();
  const client = useApi();
  const queries = useQueryClient();
  const types = useFieldTypes();
  const fields = useCollectionFields(collectionId);
  const fieldDrafts = useMemo(() => (fields.data ?? []).map(toDraft), [fields.data]);
  const deleteField = useDeleteRecord('fields');
  const [editor, setEditor] = useState<FieldEditor>(CLOSED);
  const [deleting, setDeleting] = useState<JsonApiResource | null>(null);

  const refresh = async (): Promise<void> => {
    await Promise.all([
      queries.invalidateQueries({ queryKey: recordKeys.collection(client.slug, 'fields') }),
      queries.invalidateQueries({ queryKey: recordKeys.schema(client.slug, collectionName) }),
    ]);
  };
  const open = (field: JsonApiResource | null): void =>
    setEditor((current) => ({ ...CLOSED, key: current.key + 1, open: true, field }));

  const save = async (draft: FieldDraft): Promise<void> => {
    setEditor((current) => ({ ...current, busy: true }));
    try {
      if (editor.field === null) {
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
            },
            // The field's collection is a reference: a relationship (spec p2/40 D6).
            relationships: { collectionId: { type: 'collections', id: collectionId } },
          }),
        );
      } else {
        await client.patch(
          recordPath('fields', editor.field.id),
          resourceBody(
            'fields',
            {
              attributes: {
                displayName: draft.displayName.trim(),
                required: isDerivedType(types.data, draft.type) ? false : draft.required,
                ...(formulaOf(draft, types.data) === undefined ? {} : { formula: formulaOf(draft, types.data) }),
                ...configurationOf(draft),
                ...(picklistOf(draft, types.data) === undefined ? {} : { picklist: picklistOf(draft, types.data) }),
              },
            },
            editor.field.id,
          ),
        );
      }
      await refresh();
      setEditor((current) => ({ ...current, open: false, busy: false }));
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
      <table data-testid="fields-table" className="w-full text-left text-sm">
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
          {fields.data.map((field, index) => {
            const draft = toDraft(field);
            const system = field.attributes.systemMaintained === true;
            return (
              <tr key={field.id} data-testid={`field-row-${index}`} className="border-border border-t">
                <td className="py-2 pr-4 font-mono">{draft.name}</td>
                <td className="py-2 pr-4">
                  <span className="flex items-center gap-2">
                    {draft.displayName}
                    {system ? <Badge>{t('core.field.system')}</Badge> : null}
                  </span>
                </td>
                <td className="py-2 pr-4">{typeLabel(types.data, draft.type)}</td>
                <td className="py-2 pr-4">{t(draft.required ? 'core.field.yes' : 'core.field.no')}</td>
                <td className="py-2">
                  {system ? null : (
                    <span className="flex justify-end gap-1">
                      <Button
                        variant="ghost"
                        size="sm"
                        testId={`edit-field-button-${index}`}
                        aria-label={t('core.field.editNamed', { name: draft.name })}
                        onClick={() => open(field)}
                      >
                        {t('core.field.edit')}
                      </Button>
                      <Button
                        variant="ghost"
                        size="sm"
                        testId={`delete-field-button-${index}`}
                        aria-label={t('core.field.deleteNamed', { name: draft.name })}
                        onClick={() => setDeleting(field)}
                      >
                        {t('core.field.delete')}
                      </Button>
                    </span>
                  )}
                </td>
              </tr>
            );
          })}
        </tbody>
      </table>
    );
  }

  return (
    <Section
      title={t('core.collection.fields')}
      actions={
        <Button variant="secondary" size="sm" testId="add-field-button" onClick={() => open(null)}>
          <Icon name="plus" />
          {t('core.wizard.addField')}
        </Button>
      }
    >
      {body}
      <FieldDialog
        key={editor.key}
        open={editor.open}
        onOpenChange={(isOpen) => setEditor((current) => ({ ...current, open: isOpen }))}
        mode={editor.field === null ? 'create' : 'edit'}
        initial={editor.field === null ? EMPTY_FIELD : toDraft(editor.field)}
        types={types.data}
        collectionId={collectionId}
        fields={fieldDrafts}
        {...(editor.field === null ? {} : { fieldId: editor.field.id })}
        errors={editor.errors}
        summary={editor.summary}
        busy={editor.busy}
        onSubmit={(draft) => void save(draft)}
      />
      <ConfirmDialog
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
        onConfirm={async (force) => {
          if (deleting !== null) {
            await deleteField.mutateAsync({ id: deleting.id, confirmDestructive: force });
          }
        }}
        onDone={() => void refresh()}
      />
    </Section>
  );
}

export function CollectionDetail(props: PageProps): ReactNode {
  const t = useT();
  useMessages(SETUP_MESSAGES);
  const route = useRouteTable().current?.name ?? '';
  const navigation = useNavigation();
  const { fallbacks } = useBlocks();
  const id = text(props.id);
  const collection = useRecord('collections', id ?? '', { enabled: id !== null });
  const deleteCollection = useDeleteRecord('collections');
  const [confirming, setConfirming] = useState(false);
  const [tab, setTab] = useState('fields');

  if (id === null) {
    return <Misconfigured route={route} />;
  }
  if (collection.isPending) {
    return (
      <Page testId="collection-detail-page" aria-busy="true">
        <Skeleton className="h-8 w-64" />
        <Skeleton className="h-48 w-full" />
      </Page>
    );
  }
  if (collection.isError) {
    const kind = classifyError(collection.error);
    if (kind === 'not-found') {
      return <fallbacks.NotFound what="collection" />;
    }
    if (kind === 'forbidden') {
      return <fallbacks.Forbidden />;
    }
    return (
      <Page testId="collection-detail-page">
        <ErrorMessage
          detail={isApiError(collection.error) ? collection.error.detail : null}
          requestId={isApiError(collection.error) ? collection.error.requestId : null}
          onRetry={() => void collection.refetch()}
          retryLabel={t('ui.error.retry')}
        />
      </Page>
    );
  }

  const a = collection.data.record.attributes;
  const name = typeof a.name === 'string' ? a.name : id;
  const displayName = typeof a.displayName === 'string' && a.displayName !== '' ? a.displayName : name;
  const description = typeof a.description === 'string' && a.description !== '' ? a.description : null;
  const active = a.active !== false;

  return (
    <Page testId="collection-detail-page">
      <PageHeader
        title={displayName}
        titleTestId="collection-title"
        actions={
          <div className="flex gap-2">
            {navigation.has(EDIT_ROUTE) ? (
              <RouteLink
                route={EDIT_ROUTE}
                params={{ id }}
                testId="edit-button"
                className={buttonVariants({ variant: 'secondary' })}
              >
                <Icon name="pencil" />
                {t('core.collection.edit')}
              </RouteLink>
            ) : null}
            <Button variant="danger" testId="delete-button" onClick={() => setConfirming(true)}>
              <Icon name="trash" />
              {t('core.collection.delete')}
            </Button>
          </div>
        }
      />
      <dl className="grid max-w-xl grid-cols-[auto_1fr] gap-x-6 gap-y-2 text-sm">
        <dt className="text-muted-fg">{t('core.collection.apiName')}</dt>
        <dd data-testid="collection-api-name" className="font-mono">
          {name}
        </dd>
        <dt className="text-muted-fg">{t('core.collection.status')}</dt>
        <dd data-testid="collection-status">
          <Badge tone={active ? 'success' : 'neutral'}>
            {t(active ? 'core.wizard.activeYes' : 'core.wizard.activeNo')}
          </Badge>
        </dd>
        {description === null ? null : (
          <>
            <dt className="text-muted-fg">{t('core.collection.description')}</dt>
            <dd data-testid="collection-description">{description}</dd>
          </>
        )}
      </dl>
      <Tabs
        value={tab}
        onValueChange={setTab}
        label={t('core.collection.sections')}
        tabs={[
          { value: 'fields', label: t('core.collection.fields') },
          { value: 'rules', label: t('core.rule.title') },
        ]}
      >
        <TabsPanel value="fields">
          <Fields collectionId={id} collectionName={name} />
        </TabsPanel>
        <TabsPanel value="rules">
          <ValidationRules collectionId={id} collectionName={name} />
        </TabsPanel>
      </Tabs>
      <ConfirmDialog
        open={confirming}
        onOpenChange={setConfirming}
        title={t('core.collection.deleteTitle')}
        description={t('core.collection.deleteDescription', { name: displayName })}
        onConfirm={async (force) => {
          await deleteCollection.mutateAsync({ id, confirmDestructive: force });
        }}
        onDone={() => navigation.navigate(LIST_ROUTE)}
      />
    </Page>
  );
}
