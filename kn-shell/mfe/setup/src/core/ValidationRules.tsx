// A collection's validation rules (spec p2/26 R14): the list, and a form generated from the rule's
// attributes over `POST` / `PATCH /api/validation-rules`. The server checks the formula on save,
// and its answer shows at the input.
import { ConfirmDialog, type FormSchema, JsonSchemaForm } from '@kn/blocks';
import {
  fetchAllPages,
  fieldErrors,
  filterParam,
  isApiError,
  type JsonApiResource,
  recordPath,
  resourceBody,
  sortParam,
} from '@kn/sdk';
import { recordKeys, useApi, useDeleteRecord, useFieldTypes } from '@kn/sdk/react';
import { Badge, Button, Dialog, ErrorMessage, Icon, Section, Skeleton, useT } from '@kn/ui';
import { useQuery, useQueryClient } from '@tanstack/react-query';
import { type FormEvent, type ReactNode, useMemo, useState } from 'react';
import { COLLECTIONS } from '../api.ts';
import { formulaSchema, toDraft } from './fields.ts';

const RULES = 'validation-rules';
const NEW_RULE: Readonly<Record<string, unknown>> = {};
const EDITED = [
  'name',
  'description',
  'active',
  'errorConditionFormula',
  'errorMessage',
  'errorField',
  'evaluateOn',
  'severity',
  'enforceOnClient',
];

type Translate = ReturnType<typeof useT>;

function ruleSchema(t: Translate): FormSchema {
  return {
    type: 'object',
    required: ['name', 'errorConditionFormula', 'errorMessage'],
    properties: {
      name: { type: 'string', title: t('core.rule.name'), 'x-kn-order': 1 },
      description: { type: 'string', title: t('core.rule.description'), 'x-kn-order': 2 },
      active: { type: 'boolean', title: t('core.rule.active'), default: true, 'x-kn-order': 3 },
      errorConditionFormula: {
        type: 'string',
        title: t('core.rule.condition'),
        description: t('core.rule.conditionHelp'),
        'x-kn-order': 4,
        'x-kn-widget': 'formula.boolean',
      },
      errorMessage: { type: 'string', title: t('core.rule.message'), 'x-kn-order': 5 },
      errorField: {
        type: 'string',
        title: t('core.rule.errorField'),
        'x-kn-order': 6,
        'x-kn-ref': { type: 'fields', by: 'key', within: 'self' },
      },
      evaluateOn: {
        type: 'string',
        title: t('core.rule.evaluateOn'),
        enum: ['CREATE_AND_UPDATE', 'CREATE', 'UPDATE'],
        default: 'CREATE_AND_UPDATE',
        'x-kn-order': 7,
      },
      severity: {
        type: 'string',
        title: t('core.rule.severity'),
        enum: ['ERROR', 'WARNING'],
        default: 'ERROR',
        'x-kn-order': 8,
      },
      enforceOnClient: { type: 'boolean', title: t('core.rule.enforceOnClient'), default: false, 'x-kn-order': 9 },
    },
  };
}

interface Editor {
  readonly key: number;
  readonly open: boolean;
  readonly rule: JsonApiResource | null;
  readonly value: Readonly<Record<string, unknown>>;
  readonly errors: Readonly<Record<string, string>>;
  readonly summary: readonly string[];
  readonly busy: boolean;
}

const CLOSED: Editor = { key: 0, open: false, rule: null, value: NEW_RULE, errors: {}, summary: [], busy: false };

const edited = (rule: JsonApiResource): Readonly<Record<string, unknown>> =>
  Object.fromEntries(
    EDITED.filter((key) => (rule.attributes[key] ?? null) !== null).map((key) => [key, rule.attributes[key]]),
  );

export function ValidationRules({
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
  const rules = useQuery({
    queryKey: [...recordKeys.collection(client.slug, RULES), 'list', 'all-pages', collectionId],
    queryFn: ({ signal }) =>
      fetchAllPages<JsonApiResource>(
        client,
        `/api/${RULES}`,
        [filterParam('collectionId', 'eq', collectionId), sortParam('name')],
        {
          signal,
        },
      ),
  });
  const fields = useQuery({
    queryKey: [...recordKeys.collection(client.slug, 'fields'), 'list', 'all-pages', collectionId],
    queryFn: ({ signal }) =>
      fetchAllPages<JsonApiResource>(
        client,
        '/api/fields',
        [filterParam('collectionId', 'eq', collectionId), sortParam('fieldOrder')],
        { signal },
      ),
  });
  const drafts = useMemo(() => (fields.data ?? []).map(toDraft), [fields.data]);
  const deleteRule = useDeleteRecord(RULES);
  const [editor, setEditor] = useState<Editor>(CLOSED);
  const [deleting, setDeleting] = useState<JsonApiResource | null>(null);
  const schema = useMemo(() => ruleSchema(t), [t]);
  const formula = useMemo(
    () => ({
      collectionId,
      collection: collectionName,
      usedBy: 'validation-rule' as const,
      fieldSchema: formulaSchema(drafts, types.data),
    }),
    [collectionId, collectionName, drafts, types.data],
  );

  const refresh = async (): Promise<void> => {
    await Promise.all([
      queries.invalidateQueries({ queryKey: recordKeys.collection(client.slug, RULES) }),
      queries.invalidateQueries({ queryKey: recordKeys.schema(client.slug, collectionName) }),
    ]);
  };
  const open = (rule: JsonApiResource | null): void =>
    setEditor((current) => ({
      ...CLOSED,
      key: current.key + 1,
      open: true,
      rule,
      value: rule === null ? NEW_RULE : edited(rule),
    }));

  const save = async (event: FormEvent<HTMLFormElement>): Promise<void> => {
    event.preventDefault();
    setEditor((current) => ({ ...current, busy: true }));
    try {
      if (editor.rule === null) {
        await client.post(
          `/api/${RULES}`,
          resourceBody(RULES, {
            attributes: editor.value,
            relationships: { collectionId: { type: COLLECTIONS, id: collectionId } },
          }),
        );
      } else {
        await client.patch(
          recordPath(RULES, editor.rule.id),
          resourceBody(RULES, { attributes: editor.value }, editor.rule.id),
        );
      }
      await refresh();
      setEditor((current) => ({ ...current, open: false, busy: false }));
    } catch (error) {
      if (!isApiError(error)) {
        setEditor((current) => ({ ...current, busy: false, summary: [t('core.rule.failed')] }));
        return;
      }
      const { fields: messages, summary } = fieldErrors(error);
      const errors = Object.fromEntries(Object.entries(messages).map(([key, values]) => [`/${key}`, values.join(' ')]));
      const rest =
        summary.length === 0 && Object.keys(errors).length === 0 ? [error.detail ?? t('core.rule.failed')] : summary;
      setEditor((current) => ({ ...current, busy: false, errors, summary: rest }));
    }
  };

  let body: ReactNode;
  if (rules.isPending) {
    body = (
      <div aria-busy="true">
        <Skeleton className="h-32 w-full" />
      </div>
    );
  } else if (rules.isError) {
    body = (
      <ErrorMessage
        detail={isApiError(rules.error) ? rules.error.detail : null}
        requestId={isApiError(rules.error) ? rules.error.requestId : null}
        onRetry={() => void rules.refetch()}
        retryLabel={t('ui.error.retry')}
      />
    );
  } else if (rules.data.length === 0) {
    body = <p className="text-muted-fg text-sm">{t('core.rule.none')}</p>;
  } else {
    body = (
      <table data-testid="rules-table" className="w-full text-left text-sm">
        <thead className="text-muted-fg">
          <tr>
            <th className="py-2 pr-4 font-medium">{t('core.rule.name')}</th>
            <th className="py-2 pr-4 font-medium">{t('core.rule.condition')}</th>
            <th className="py-2 pr-4 font-medium">{t('core.rule.severity')}</th>
            <th className="py-2 pr-4 font-medium">{t('core.rule.active')}</th>
            <th className="py-2 font-medium">
              <span className="sr-only">{t('core.field.actions')}</span>
            </th>
          </tr>
        </thead>
        <tbody>
          {rules.data.map((rule, index) => (
            <tr key={rule.id} data-testid={`rule-row-${index}`} className="border-border border-t">
              <td className="py-2 pr-4">{String(rule.attributes.name ?? '')}</td>
              <td className="py-2 pr-4 font-mono">{String(rule.attributes.errorConditionFormula ?? '')}</td>
              <td className="py-2 pr-4">
                <Badge>{String(rule.attributes.severity ?? '')}</Badge>
              </td>
              <td className="py-2 pr-4">{t(rule.attributes.active === false ? 'core.field.no' : 'core.field.yes')}</td>
              <td className="py-2">
                <span className="flex justify-end gap-1">
                  <Button variant="ghost" size="sm" testId={`edit-rule-button-${index}`} onClick={() => open(rule)}>
                    {t('core.field.edit')}
                  </Button>
                  <Button
                    variant="ghost"
                    size="sm"
                    testId={`delete-rule-button-${index}`}
                    onClick={() => setDeleting(rule)}
                  >
                    {t('core.field.delete')}
                  </Button>
                </span>
              </td>
            </tr>
          ))}
        </tbody>
      </table>
    );
  }

  return (
    <Section
      title={t('core.rule.title')}
      actions={
        <Button variant="secondary" size="sm" testId="add-rule-button" onClick={() => open(null)}>
          <Icon name="plus" />
          {t('core.rule.add')}
        </Button>
      }
    >
      {body}
      <Dialog
        key={editor.key}
        open={editor.open}
        onOpenChange={(isOpen) => setEditor((current) => ({ ...current, open: isOpen }))}
        title={t(editor.rule === null ? 'core.rule.addTitle' : 'core.rule.editTitle')}
        testId="rule-dialog"
      >
        <form noValidate onSubmit={(event) => void save(event)} className="flex flex-col gap-4">
          {editor.summary.length === 0 ? null : (
            <ErrorMessage title={t('core.rule.failed')} detail={editor.summary.join(' ')} />
          )}
          <JsonSchemaForm
            schema={schema}
            value={editor.value}
            onChange={(value) => setEditor((current) => ({ ...current, value }))}
            errors={editor.errors}
            idPrefix="rule"
            disabled={editor.busy}
            formula={formula}
            record={collectionName}
          />
          <div className="flex justify-end gap-2">
            <Button variant="secondary" onClick={() => setEditor((current) => ({ ...current, open: false }))}>
              {t('ui.dialog.cancel')}
            </Button>
            <Button
              type="submit"
              disabled={editor.busy}
              aria-busy={editor.busy || undefined}
              testId="rule-dialog-submit"
            >
              {t('core.rule.save')}
            </Button>
          </div>
        </form>
      </Dialog>
      <ConfirmDialog
        open={deleting !== null}
        onOpenChange={(isOpen) => {
          if (!isOpen) {
            setDeleting(null);
          }
        }}
        title={t('core.rule.deleteTitle')}
        description={t('core.rule.deleteDescription', { name: String(deleting?.attributes.name ?? '') })}
        onConfirm={async (force) => {
          if (deleting !== null) {
            await deleteRule.mutateAsync({ id: deleting.id, confirmDestructive: force });
          }
        }}
        onDone={() => void refresh()}
      />
    </Section>
  );
}
