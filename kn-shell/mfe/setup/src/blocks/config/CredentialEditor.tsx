// `kn.credential-editor` (kn-dev spec p3/05 C2–C4, C8, C11, C21): creates and edits one credential
// of a tenant (`credentials`, the generic record routes) or of the platform
// (`platform-credentials`, `/api/admin/…`). The form is the credential type's schemas: each
// `propertiesSchema` member through the field control, each `secretSchema` member through spec
// p2/21's write-only control (masked, never prefilled). On an edit a blank secret keeps the stored
// one, Clear sends `secret: null`, and `meta.secretCleared` is announced. Only types whose `scopes`
// hold the resource's scope are offered; the type and the name are fixed after create. The typed
// secret lives only in the form's state until the write, then is dropped; no answer holds one.
// The block is the page, so it renders the page's one `h1` (kn-dev spec p1/11): the create title
// on a new credential, the credential's label once it is read. The form's own title is an `h2`:
// `kn.platform-credentials` embeds the same form under its own `h1`.

import { FieldControl } from '@kn/blocks';
import type { ViewComponentProps } from '@kn/blocks/view-runtime';
import { ApiError, fetchAllByKey } from '@kn/sdk';
import { useApi } from '@kn/sdk/react';
import { useNavigation, useRouteTable } from '@kn/shell-api';
import {
  AlertDialog,
  Badge,
  Button,
  Checkbox,
  ErrorMessage,
  Field,
  Input,
  Label,
  NativeSelect,
  Page,
  PageHeader,
  Section,
  Skeleton,
  useT,
} from '@kn/ui';
import { useQuery, useQueryClient } from '@tanstack/react-query';
import { type FormEvent, type ReactNode, useState } from 'react';
import { CREDENTIAL_TYPES, CREDENTIALS, PLATFORM_CREDENTIALS } from '../../api.ts';
import {
  type CredentialType,
  credentialType,
  DraftError,
  type DraftValue,
  memberField,
  propertiesDraft,
  propertiesValue,
  secretValue,
  testResult,
} from '../../core/credentials.ts';
import { CredentialTestDialog, PLATFORM_TESTS, TENANT_TESTS, type TestTarget } from '../../core/credentialTest.tsx';
import { routeOf, text } from '../pages/props.ts';

/** The two credential resources: a tenant's and the platform's. */
export type CredentialResource = typeof CREDENTIALS | typeof PLATFORM_CREDENTIALS;

interface ResourceConfig {
  readonly path: `/api/${string}`;
  /** The `credential-types` scope a credential of this resource needs (C8). */
  readonly scope: 'tenant' | 'platform';
  readonly tests: TestTarget;
}

export const RESOURCES: Readonly<Record<CredentialResource, ResourceConfig>> = {
  [CREDENTIALS]: { path: `/api/${CREDENTIALS}`, scope: 'tenant', tests: TENANT_TESTS },
  [PLATFORM_CREDENTIALS]: { path: `/api/admin/${PLATFORM_CREDENTIALS}`, scope: 'platform', tests: PLATFORM_TESTS },
};

export function resourceOf(value: unknown): CredentialResource | null {
  return value === CREDENTIALS || value === PLATFORM_CREDENTIALS ? value : null;
}

export interface Credential {
  readonly id: string;
  readonly attributes: {
    readonly name: string;
    readonly displayName?: string | null;
    readonly credentialType: string;
    readonly description?: string | null;
    readonly active: boolean;
    readonly properties: Readonly<Record<string, unknown>>;
    readonly secretSet: boolean;
    readonly lastTestedAt?: string | null;
    readonly lastTestStatus?: string | null;
    readonly lastTestCode?: string | null;
  };
}

export const labelOf = (credential: Credential): string =>
  credential.attributes.displayName === undefined ||
  credential.attributes.displayName === null ||
  credential.attributes.displayName === ''
    ? credential.attributes.name
    : credential.attributes.displayName;

const when = (value: string | null | undefined): string =>
  value === null || value === undefined || Number.isNaN(Date.parse(value))
    ? ''
    : new Intl.DateTimeFormat(undefined, { dateStyle: 'medium', timeStyle: 'short' }).format(new Date(value));

export interface WriteFailure {
  readonly key: string;
  readonly detail: string | null;
}

/**
 * A refused write's message. A secret's error is the vault's own static text (C3), shown by key and
 * never with the server's detail; so are a type outside the resource's scope (C8), a credential a
 * setting names (`IN_USE`) and a write a PAT may not make (C10). No value is echoed.
 */
export function writeFailure(error: unknown): WriteFailure {
  if (!(error instanceof ApiError)) {
    return { key: 'core.credentialEditor.saveError', detail: null };
  }
  const pointer = error.errors[0]?.source?.pointer ?? '';
  if (pointer.startsWith('/data/attributes/secret')) {
    return { key: 'core.credentialEditor.secretRefused', detail: null };
  }
  if (error.code === 'credentialTypeNotAllowed') {
    return { key: 'core.credentialEditor.typeNotAllowed', detail: null };
  }
  if (error.status === 409 && error.code === 'IN_USE') {
    return { key: 'core.credentialEditor.inUse', detail: null };
  }
  if (error.status === 403 && error.code === 'DESTRUCTIVE_NEEDS_SESSION') {
    return { key: 'core.credentialEditor.needsSession', detail: null };
  }
  if (error.status === 403) {
    return { key: 'core.credentialEditor.denied', detail: null };
  }
  return { key: 'core.credentialEditor.saveError', detail: error.detail };
}

/** Every `credential-types` row, read once per page by key. */
export function useCredentialTypes() {
  const api = useApi();
  return useQuery({
    queryKey: [CREDENTIAL_TYPES, api.slug],
    queryFn: async ({ signal }) =>
      (await fetchAllByKey(api, `/api/${CREDENTIAL_TYPES}`, 'key', [], { signal }))
        .map((row) => credentialType(row.attributes as Readonly<Record<string, unknown>>))
        .filter((entry): entry is CredentialType => entry !== null),
  });
}

export interface CredentialFormProps {
  readonly resource: CredentialResource;
  /** Every credential type; a create offers those of the resource's scope. */
  readonly types: readonly CredentialType[];
  /** The credential being edited; null for a new one. */
  readonly editing: Credential | null;
  readonly etag?: string | null;
  readonly onSaved: (saved: { readonly id: string; readonly secretCleared: boolean }) => void;
  readonly onCancel: () => void;
}

export function CredentialForm({ resource, types, editing, etag, onSaved, onCancel }: CredentialFormProps): ReactNode {
  const t = useT();
  const api = useApi();
  const config = RESOURCES[resource];
  const create = editing === null;
  const offered = create ? types.filter((entry) => entry.scopes.includes(config.scope)) : types;
  const [typeKey, setTypeKey] = useState(editing?.attributes.credentialType ?? offered[0]?.key ?? '');
  const type = offered.find((entry) => entry.key === typeKey) ?? null;
  const [name, setName] = useState(editing?.attributes.name ?? '');
  const [displayName, setDisplayName] = useState(editing?.attributes.displayName ?? '');
  const [description, setDescription] = useState(editing?.attributes.description ?? '');
  const [active, setActive] = useState(editing?.attributes.active ?? true);
  const [properties, setProperties] = useState<Record<string, DraftValue>>(() =>
    type === null ? {} : propertiesDraft(type.propertiesSchema, editing?.attributes.properties ?? null),
  );
  // The typed secret: never prefilled, never read back, dropped after the write.
  const [secret, setSecret] = useState<Record<string, string>>({});
  const [clearSecret, setClearSecret] = useState(false);
  const [failure, setFailure] = useState<WriteFailure | null>(null);
  const [badMember, setBadMember] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const chooseType = (key: string) => {
    setTypeKey(key);
    const next = offered.find((entry) => entry.key === key);
    setProperties(next === undefined ? {} : propertiesDraft(next.propertiesSchema, null));
    setSecret({});
  };
  const submit = async (event: FormEvent) => {
    event.preventDefault();
    if (type === null) return;
    setFailure(null);
    setBadMember(null);
    let value: Record<string, unknown>;
    try {
      value = propertiesValue(type.propertiesSchema, properties);
    } catch (error) {
      if (error instanceof DraftError) {
        setBadMember(error.member);
        return;
      }
      throw error;
    }
    const typed = secretValue(secret, clearSecret);
    const attributes: Record<string, unknown> = {
      displayName: displayName === '' ? null : displayName,
      description: description === '' ? null : description,
      active,
      properties: value,
      ...(typed === undefined ? {} : { secret: typed }),
    };
    setBusy(true);
    try {
      if (editing === null) {
        const answer = await api.post<{ readonly data?: { readonly id?: string } }>(config.path, {
          data: { type: resource, attributes: { name, credentialType: type.key, ...attributes } },
        });
        setSecret({});
        onSaved({ id: answer.data?.data?.id ?? '', secretCleared: false });
      } else {
        const answer = await api.patch<{ readonly meta?: { readonly secretCleared?: boolean } }>(
          `${config.path}/${encodeURIComponent(editing.id)}`,
          { data: { type: resource, id: editing.id, attributes } },
          etag === null || etag === undefined ? {} : { ifMatch: etag },
        );
        setSecret({});
        setClearSecret(false);
        onSaved({ id: editing.id, secretCleared: answer.data?.meta?.secretCleared === true });
      }
    } catch (error) {
      setFailure(writeFailure(error));
    } finally {
      setBusy(false);
    }
  };
  const keepHint = create ? null : t('core.credentialEditor.keepSecret');
  return (
    <Section
      title={t(create ? 'core.credentialEditor.create' : 'core.credentialEditor.editTitle', {
        name: editing === null ? '' : labelOf(editing),
      })}
    >
      <form
        className="grid gap-3"
        onSubmit={(event) => void submit(event)}
        data-testid="credential-editor-form"
        autoComplete="off"
      >
        {create && offered.length === 0 ? (
          <ErrorMessage title={t('core.credentialEditor.noTypes')} testId="credential-editor-no-types" />
        ) : null}
        <div className="grid gap-2 sm:grid-cols-2">
          <Field id="credential-editor-type" label={t('core.credentialEditor.type')} required={create}>
            {(aria) => (
              <NativeSelect
                {...aria}
                value={typeKey}
                disabled={!create}
                onChange={(event) => chooseType(event.target.value)}
              >
                {offered.map((entry) => (
                  <option key={entry.key} value={entry.key}>
                    {entry.displayName}
                  </option>
                ))}
              </NativeSelect>
            )}
          </Field>
          <Field
            id="credential-editor-name"
            label={t('core.credentialEditor.name')}
            description={t('core.credentialEditor.nameHint')}
            required={create}
          >
            {(aria) => (
              <Input
                {...aria}
                required={create}
                readOnly={!create}
                value={name}
                onChange={(event) => setName(event.target.value)}
              />
            )}
          </Field>
          <Field id="credential-editor-display-name" label={t('core.credentialEditor.displayName')}>
            {(aria) => <Input {...aria} value={displayName} onChange={(event) => setDisplayName(event.target.value)} />}
          </Field>
          <Field id="credential-editor-description" label={t('core.credentialEditor.description')}>
            {(aria) => <Input {...aria} value={description} onChange={(event) => setDescription(event.target.value)} />}
          </Field>
        </div>
        <div className="flex items-center gap-2">
          <Checkbox
            id="credential-editor-active"
            checked={active}
            onCheckedChange={(checked) => setActive(checked === true)}
          />
          <Label htmlFor="credential-editor-active">{t('core.credentialEditor.active')}</Label>
        </div>
        {type === null ? null : (
          <>
            <fieldset className="grid gap-2 sm:grid-cols-2" data-testid="credential-editor-properties">
              <legend>{t('core.credentialEditor.properties')}</legend>
              {Object.entries(type.propertiesSchema.properties).map(([member, schema]) => (
                <FieldControl
                  key={`${type.key}-${member}`}
                  id={`credential-editor-property-${member}`}
                  field={memberField(`property-${member}`, schema, {
                    required: type.propertiesSchema.required.includes(member),
                  })}
                  value={properties[member] ?? ''}
                  error={badMember === member ? t('core.credentialEditor.badValue') : null}
                  onChange={(next) =>
                    setProperties({ ...properties, [member]: typeof next === 'boolean' ? next : String(next ?? '') })
                  }
                />
              ))}
            </fieldset>
            <fieldset className="grid gap-2 sm:grid-cols-2" data-testid="credential-editor-secret">
              <legend>{t('core.credentialEditor.secret')}</legend>
              {editing === null ? null : (
                <p className="sm:col-span-2" data-testid="credential-editor-secret-state">
                  {t(
                    editing.attributes.secretSet ? 'core.credentialEditor.secretSet' : 'core.credentialEditor.noSecret',
                  )}
                </p>
              )}
              {Object.entries(type.secretSchema.properties).map(([member, schema]) => (
                <FieldControl
                  key={`${type.key}-${member}`}
                  id={`credential-editor-secret-${member}`}
                  field={memberField(`secret-${member}`, schema, { required: false, secret: true, keepHint })}
                  value={secret[member] ?? ''}
                  disabled={clearSecret}
                  onChange={(next) => setSecret({ ...secret, [member]: typeof next === 'string' ? next : '' })}
                />
              ))}
              {editing?.attributes.secretSet === true ? (
                <div className="flex items-center gap-2 sm:col-span-2">
                  <Checkbox
                    id="credential-editor-clear-secret"
                    testId="credential-editor-clear-secret"
                    checked={clearSecret}
                    onCheckedChange={(checked) => {
                      setClearSecret(checked === true);
                      setSecret({});
                    }}
                  />
                  <Label htmlFor="credential-editor-clear-secret">{t('core.credentialEditor.clearSecret')}</Label>
                </div>
              ) : null}
            </fieldset>
          </>
        )}
        {failure === null ? null : (
          <ErrorMessage title={t(failure.key)} detail={failure.detail} testId="error-message" />
        )}
        <div className="flex gap-2">
          <Button type="submit" disabled={busy || type === null} testId="credential-editor-save">
            {t('core.credentialEditor.save')}
          </Button>
          <Button
            variant="secondary"
            onClick={() => {
              setSecret({});
              onCancel();
            }}
          >
            {t('core.credentialEditor.cancel')}
          </Button>
        </div>
      </form>
    </Section>
  );
}

/** A credential's last test: its closed status and code, and when. */
export function LastTest({ credential }: { readonly credential: Credential }): ReactNode {
  const t = useT();
  const result = testResult({ status: credential.attributes.lastTestStatus, code: credential.attributes.lastTestCode });
  if (result === null) {
    return <span>{t('core.credentialEditor.neverTested')}</span>;
  }
  return (
    <span className="flex flex-wrap items-center gap-1" data-testid="credential-last-test">
      <Badge tone={result.status === 'PASSED' ? 'success' : 'danger'}>
        {t(result.status === 'PASSED' ? 'core.credentialTest.passed' : 'core.credentialTest.failed')}
      </Badge>
      <code>{result.code}</code>
      <span>{when(credential.attributes.lastTestedAt)}</span>
    </span>
  );
}

/** The block: a new credential (no `id`) or one credential by `id`, with its Test and Delete. */
export function CredentialEditor({ props }: ViewComponentProps): ReactNode {
  const t = useT();
  const api = useApi();
  const queries = useQueryClient();
  const navigation = useNavigation();
  const table = useRouteTable();
  const resource = resourceOf(props.resource) ?? CREDENTIALS;
  const config = RESOURCES[resource];
  const id = text(props.id);
  const listRoute = routeOf(props.listRoute);
  const recordRoute = routeOf(props.recordRoute);
  const go = (route: string | undefined, params: Readonly<Record<string, string>> = {}) => {
    if (route !== undefined && table.rows.some((row) => row.name === route)) {
      navigation.navigate(route, params);
    }
  };
  const types = useCredentialTypes();
  const recordKey = [resource, api.slug, 'credential-editor', id];
  const record = useQuery({
    queryKey: recordKey,
    enabled: id !== null,
    queryFn: async ({ signal }) => {
      const answer = await api.get<{ readonly data: Credential }>(`${config.path}/${encodeURIComponent(id ?? '')}`, {
        signal,
      });
      return { credential: answer.data.data, etag: answer.etag };
    },
  });
  const [notice, setNotice] = useState<string | null>(null);
  const [testing, setTesting] = useState(false);
  const [deleting, setDeleting] = useState(false);
  const [deleteFailure, setDeleteFailure] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const refresh = () => void queries.invalidateQueries({ queryKey: recordKey });
  const pending = types.isPending || (id !== null && record.isPending);
  const failed = types.isError || (id !== null && record.isError);
  const notFound = record.error instanceof ApiError && record.error.status === 404;
  const credential = id === null ? null : (record.data?.credential ?? null);
  // A new credential has its title at once; an existing one has none until it is read.
  let title: string | null = null;
  if (id === null) {
    title = t('core.credentialEditor.create');
  } else if (credential !== null) {
    title = labelOf(credential);
  }
  const remove = async () => {
    if (credential === null) return;
    setBusy(true);
    setDeleteFailure(null);
    try {
      await api.delete(`${config.path}/${encodeURIComponent(credential.id)}`);
      setDeleting(false);
      go(listRoute);
    } catch (error) {
      setDeleteFailure(writeFailure(error).key);
    } finally {
      setBusy(false);
    }
  };
  return (
    <Page testId="credential-editor">
      {title === null ? null : <PageHeader title={title} titleTestId="credential-editor-title" />}
      {pending ? <Skeleton /> : null}
      {failed ? (
        <ErrorMessage
          title={t(notFound ? 'core.credentialEditor.notFound' : 'core.credentialEditor.error')}
          {...(notFound
            ? {}
            : {
                onRetry: () => {
                  void types.refetch();
                  if (id !== null) void record.refetch();
                },
              })}
          testId="error-message"
        />
      ) : null}
      {notice === null ? null : (
        <p role="status" data-testid="credential-editor-notice">
          {t(notice)}
        </p>
      )}
      {credential === null ? null : (
        <div className="flex flex-wrap items-center gap-2" data-testid="credential-editor-summary">
          <LastTest credential={credential} />
          <Button size="sm" variant="secondary" onClick={() => setTesting(true)} testId="credential-editor-test">
            {t('core.credentialTest.action')}
          </Button>
          <Button
            size="sm"
            variant="danger"
            onClick={() => {
              setDeleteFailure(null);
              setDeleting(true);
            }}
            testId="credential-editor-delete"
          >
            {t('core.credentialEditor.delete')}
          </Button>
        </div>
      )}
      {pending || failed || types.data === undefined || (id !== null && credential === null) ? null : (
        <CredentialForm
          key={record.data?.etag ?? credential?.id ?? 'new'}
          resource={resource}
          types={types.data}
          editing={credential}
          etag={record.data?.etag ?? null}
          onCancel={() => go(listRoute)}
          onSaved={(saved) => {
            if (credential === null) {
              go(recordRoute, { id: saved.id });
              setNotice('core.credentialEditor.saved');
            } else {
              setNotice(saved.secretCleared ? 'core.credentialEditor.secretCleared' : 'core.credentialEditor.saved');
              refresh();
            }
          }}
        />
      )}
      {testing && credential !== null ? (
        <CredentialTestDialog
          target={config.tests}
          credential={{ type: resource, id: credential.id }}
          label={labelOf(credential)}
          close={() => setTesting(false)}
          onTested={refresh}
        />
      ) : null}
      <AlertDialog
        open={deleting}
        onOpenChange={(open) => {
          if (!open) setDeleting(false);
        }}
        title={t('core.credentialEditor.deleteTitle', { name: credential === null ? '' : labelOf(credential) })}
        description={t('core.credentialEditor.deleteBody')}
        confirmLabel={t('core.credentialEditor.delete')}
        cancelLabel={t('core.credentialEditor.cancel')}
        tone="danger"
        busy={busy}
        onConfirm={() => void remove()}
        testId="credential-editor-delete-dialog"
      >
        {deleteFailure === null ? null : <ErrorMessage title={t(deleteFailure)} testId="error-message" />}
      </AlertDialog>
    </Page>
  );
}
