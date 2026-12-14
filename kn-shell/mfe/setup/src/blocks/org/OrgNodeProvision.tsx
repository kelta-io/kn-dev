// `core.org-node-provision` (kn-dev spec p9/13 R16; p9/12 R6–R14): a new node below `parent` from a
// template, in one `POST /api/org-node-provisions`. It reads the templates, the node types and the
// parent, and offers only the templates whose type's `allowedParents` hold the parent's type. The
// form takes the name, the description, the template and the external key (always shown: only the
// root sets one, and a node admin's value is refused at its field; the block does not guess the
// caller's binding), and, when the template names an `adminProfile` and the caller holds
// MANAGE_USERS, the first admin's email and names. A `201` opens the new node's page (`nodeRoute`
// with `id`); each refusal shows at its pointer. A lost answer is never sent again: a retry with the
// same external key would be `409`, so the block says to look for the node first. The server judges
// everything; without MANAGE_ORG_TREE the block reads nothing.
import type { ViewComponentProps } from '@kn/blocks/view-runtime';
import { isApiError } from '@kn/sdk';
import { useApi } from '@kn/sdk/react';
import { useNavigation, usePermissions } from '@kn/shell-api';
import { Button, ErrorMessage, Field, Input, NativeSelect, Textarea, useT } from '@kn/ui';
import { useQuery } from '@tanstack/react-query';
import { type FormEvent, type ReactNode, useState } from 'react';
import { ORG_NODE_PROVISIONS, ORG_NODE_TEMPLATES, ORG_NODE_TYPES, ORG_NODES } from '../../api.ts';
import { text } from '../pages/props.ts';

/** One page is enough: templates and types are config, a handful per tenant. */
const PAGE = { 'page[size]': '200' };

interface Template {
  readonly id: string;
  readonly label: string;
  readonly nodeType: string;
  readonly adminProfile: string | null;
}

type Attributes = Readonly<Record<string, unknown>>;
interface ListDocument {
  readonly data?: readonly { readonly id?: unknown; readonly attributes?: Attributes }[];
}
interface OneDocument {
  readonly data?: { readonly id?: unknown; readonly attributes?: Attributes };
}

/** A field's test id and control id: `org-node-provision-admin-email`. */
const idOf = (field: string): string => `org-node-provision-${field.replace(/[A-Z]/g, (c) => `-${c.toLowerCase()}`)}`;

const str = (value: unknown): string | null => (typeof value === 'string' && value !== '' ? value : null);

/** The fields a refusal can stand at, by its pointer. */
export type ProvisionField =
  | 'name'
  | 'description'
  | 'template'
  | 'externalKey'
  | 'adminEmail'
  | 'adminFirstName'
  | 'adminLastName'
  | 'form';

const POINTERS: Readonly<Record<string, ProvisionField>> = {
  '/data/attributes/name': 'name',
  '/data/attributes/description': 'description',
  '/data/attributes/externalKey': 'externalKey',
  '/data/relationships/template': 'template',
  '/data/attributes/admin': 'adminEmail',
  '/data/attributes/admin/email': 'adminEmail',
  '/data/attributes/admin/firstName': 'adminFirstName',
  '/data/attributes/admin/lastName': 'adminLastName',
};

/** Each refusal at its field; one without a known pointer (the parent's, a quota's) is the form's. */
export function refusalsByField(
  errors: readonly {
    readonly detail?: string;
    readonly title?: string;
    readonly code?: string;
    readonly source?: { readonly pointer?: string };
  }[],
): Partial<Record<ProvisionField, string>> {
  const out: Partial<Record<ProvisionField, string>> = {};
  for (const error of errors) {
    const pointer = error.source?.pointer ?? '';
    const field = POINTERS[pointer] ?? (pointer.startsWith('/data/attributes/admin/') ? 'adminEmail' : 'form');
    const message = error.detail ?? error.title ?? error.code ?? '';
    out[field] = out[field] === undefined ? message : `${out[field]} ${message}`;
  }
  return out;
}

/** The templates a node of type `parentType` may take: the template's type allows it as parent. */
export function offeredTemplates(
  templates: readonly Template[],
  allowedParents: ReadonlyMap<string, readonly string[]>,
  parentType: string,
): readonly Template[] {
  return templates.filter((template) => allowedParents.get(template.nodeType)?.includes(parentType) === true);
}

export function OrgNodeProvision({ props }: ViewComponentProps): ReactNode {
  const t = useT();
  const permissions = usePermissions();
  const parent = text(props.parent);
  const mayProvision = permissions.systemPermissions.MANAGE_ORG_TREE === true;
  if (!mayProvision) {
    return (
      <p data-testid="org-node-provision-not-allowed" className="text-muted-fg text-sm">
        {t('setup.orgNodeProvision.notAllowed')}
      </p>
    );
  }
  if (parent === null) {
    return (
      <p data-testid="org-node-provision-no-parent" className="text-muted-fg text-sm">
        {t('setup.orgNodeProvision.noParent')}
      </p>
    );
  }
  return <ProvisionForm parent={parent} nodeRoute={text(props.nodeRoute)} />;
}

function useProvisionChoices(parent: string) {
  const api = useApi();
  return useQuery({
    queryKey: ['org-node-provision', api.slug, parent],
    queryFn: async ({ signal }) => {
      const [templates, types, node] = await Promise.all([
        api.get<ListDocument>(`/api/${ORG_NODE_TEMPLATES}`, { signal, query: PAGE }),
        api.get<ListDocument>(`/api/${ORG_NODE_TYPES}`, { signal, query: PAGE }),
        api.get<OneDocument>(`/api/${ORG_NODES}/${encodeURIComponent(parent)}`, {
          signal,
          query: { [`fields[${ORG_NODES}]`]: 'name,nodeType' },
        }),
      ]);
      const allowed = new Map<string, readonly string[]>();
      for (const row of types.data.data ?? []) {
        const name = str(row.attributes?.name);
        const parents = row.attributes?.allowedParents;
        if (name !== null) {
          allowed.set(name, Array.isArray(parents) ? parents.filter((p): p is string => typeof p === 'string') : []);
        }
      }
      const all = (templates.data.data ?? []).flatMap((row): Template[] => {
        const id = str(row.id);
        const nodeType = str(row.attributes?.nodeType);
        if (id === null || nodeType === null) return [];
        const label = str(row.attributes?.displayName) ?? str(row.attributes?.name) ?? id;
        return [{ id, label, nodeType, adminProfile: str(row.attributes?.adminProfile) }];
      });
      const parentType = str(node.data.data?.attributes?.nodeType) ?? '';
      return {
        parentName: str(node.data.data?.attributes?.name) ?? parent,
        templates: offeredTemplates(all, allowed, parentType),
      };
    },
  });
}

type Outcome =
  | { readonly kind: 'idle' }
  | { readonly kind: 'sending' }
  | { readonly kind: 'refused'; readonly fields: Partial<Record<ProvisionField, string>> }
  | { readonly kind: 'lost' }
  | { readonly kind: 'created'; readonly id: string };

function ProvisionForm({
  parent,
  nodeRoute,
}: {
  readonly parent: string;
  readonly nodeRoute: string | null;
}): ReactNode {
  const t = useT();
  const api = useApi();
  const navigation = useNavigation();
  const permissions = usePermissions();
  const choices = useProvisionChoices(parent);
  const [name, setName] = useState('');
  const [description, setDescription] = useState('');
  const [templateId, setTemplateId] = useState('');
  const [externalKey, setExternalKey] = useState('');
  const [adminEmail, setAdminEmail] = useState('');
  const [adminFirstName, setAdminFirstName] = useState('');
  const [adminLastName, setAdminLastName] = useState('');
  const [outcome, setOutcome] = useState<Outcome>({ kind: 'idle' });

  if (choices.isPending) {
    return (
      <p data-testid="org-node-provision-loading" className="text-muted-fg text-sm">
        {t('setup.orgNodeProvision.loading')}
      </p>
    );
  }
  if (choices.isError) {
    return (
      <div data-testid="org-node-provision-error">
        <ErrorMessage
          title={t('setup.orgNodeProvision.readFailed')}
          onRetry={() => void choices.refetch()}
          retryLabel={t('setup.orgNodeProvision.retry')}
        />
      </div>
    );
  }
  const templates = choices.data.templates;
  if (templates.length === 0) {
    return (
      <p data-testid="org-node-provision-none" className="text-muted-fg text-sm">
        {t('setup.orgNodeProvision.noTemplates', { parent: choices.data.parentName })}
      </p>
    );
  }
  const template = templates.find((candidate) => candidate.id === templateId) ?? null;
  const withAdmin = template?.adminProfile != null && permissions.systemPermissions.MANAGE_USERS === true;
  const fields = outcome.kind === 'refused' ? outcome.fields : {};
  const busy = outcome.kind === 'sending';

  async function submit(event: FormEvent): Promise<void> {
    event.preventDefault();
    if (busy || template === null) return;
    setOutcome({ kind: 'sending' });
    const admin =
      withAdmin && adminEmail.trim() !== ''
        ? {
            admin: {
              email: adminEmail.trim(),
              ...(adminFirstName.trim() === '' ? {} : { firstName: adminFirstName.trim() }),
              ...(adminLastName.trim() === '' ? {} : { lastName: adminLastName.trim() }),
            },
          }
        : {};
    try {
      const answer = await api.post<OneDocument>(`/api/${ORG_NODE_PROVISIONS}`, {
        data: {
          type: ORG_NODE_PROVISIONS,
          attributes: {
            name: name.trim(),
            ...(description.trim() === '' ? {} : { description: description.trim() }),
            ...(externalKey.trim() === '' ? {} : { externalKey: externalKey.trim() }),
            ...admin,
          },
          relationships: {
            template: { data: { type: ORG_NODE_TEMPLATES, id: template.id } },
            parent: { data: { type: ORG_NODES, id: parent } },
          },
        },
      });
      const id = str(answer.data.data?.id);
      if (id === null) {
        setOutcome({ kind: 'lost' });
        return;
      }
      setOutcome({ kind: 'created', id });
      if (nodeRoute !== null && navigation.has(nodeRoute)) {
        navigation.navigate(nodeRoute, { id });
      }
    } catch (error) {
      // A timeout or a failed fetch may have committed (p9/12 R13): never sent again here.
      if (!isApiError(error) || error.kind === 'timeout' || error.kind === 'network') {
        setOutcome({ kind: 'lost' });
        return;
      }
      const refusals = refusalsByField(error.errors);
      setOutcome({
        kind: 'refused',
        fields: Object.keys(refusals).length === 0 ? { form: t('setup.orgNodeProvision.failed') } : refusals,
      });
    }
  }

  const control = (
    id: ProvisionField,
    label: string,
    value: string,
    set: (value: string) => void,
    options: { readonly required?: boolean; readonly type?: string; readonly description?: string } = {},
  ): ReactNode => (
    <Field
      id={idOf(id)}
      label={label}
      error={fields[id] ?? null}
      required={options.required === true}
      description={options.description ?? null}
    >
      {(aria) => (
        <Input
          {...aria}
          type={options.type ?? 'text'}
          testId={idOf(id)}
          value={value}
          disabled={busy}
          onChange={(event) => set(event.target.value)}
        />
      )}
    </Field>
  );

  return (
    <form
      data-testid="org-node-provision"
      className="flex max-w-xl flex-col gap-3"
      noValidate
      onSubmit={(event) => void submit(event)}
    >
      {control('name', t('setup.orgNodeProvision.name'), name, setName, { required: true })}
      <Field
        id="org-node-provision-description"
        label={t('setup.orgNodeProvision.description')}
        error={fields.description ?? null}
      >
        {(aria) => (
          <Textarea
            {...aria}
            testId="org-node-provision-description"
            value={description}
            disabled={busy}
            onChange={(event) => setDescription(event.target.value)}
          />
        )}
      </Field>
      <Field
        id="org-node-provision-template"
        label={t('setup.orgNodeProvision.template')}
        error={fields.template ?? null}
        required
      >
        {(aria) => (
          <NativeSelect
            {...aria}
            testId="org-node-provision-template"
            value={templateId}
            disabled={busy}
            onChange={(event) => setTemplateId(event.target.value)}
          >
            <option value="">{t('setup.orgNodeProvision.chooseTemplate')}</option>
            {templates.map((candidate) => (
              <option key={candidate.id} value={candidate.id}>
                {candidate.label}
              </option>
            ))}
          </NativeSelect>
        )}
      </Field>
      {control('externalKey', t('setup.orgNodeProvision.externalKey'), externalKey, setExternalKey, {
        description: t('setup.orgNodeProvision.externalKeyHint'),
      })}
      {withAdmin ? (
        <fieldset data-testid="org-node-provision-admin" className="flex flex-col gap-3">
          <legend className="font-medium text-sm">{t('setup.orgNodeProvision.admin')}</legend>
          {control('adminEmail', t('setup.orgNodeProvision.adminEmail'), adminEmail, setAdminEmail, {
            type: 'email',
          })}
          {control('adminFirstName', t('setup.orgNodeProvision.adminFirstName'), adminFirstName, setAdminFirstName)}
          {control('adminLastName', t('setup.orgNodeProvision.adminLastName'), adminLastName, setAdminLastName)}
        </fieldset>
      ) : null}
      {fields.form === undefined ? null : (
        <p role="alert" data-testid="org-node-provision-form-error" className="text-danger text-sm">
          {fields.form}
        </p>
      )}
      <div role="status" aria-live="polite" data-testid="org-node-provision-status" className="text-sm">
        {outcome.kind === 'lost' ? t('setup.orgNodeProvision.lost') : null}
        {outcome.kind === 'created' ? t('setup.orgNodeProvision.created') : null}
      </div>
      <div>
        <Button
          type="submit"
          testId="org-node-provision-submit"
          disabled={
            busy || template === null || name.trim() === '' || outcome.kind === 'created' || outcome.kind === 'lost'
          }
        >
          {t('setup.orgNodeProvision.submit')}
        </Button>
      </div>
    </form>
  );
}
