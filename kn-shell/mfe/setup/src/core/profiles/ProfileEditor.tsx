// The profile editor (`core.profile-editor`; kn-dev spec p2/04 → The shell, R13, R16, C5, C6):
// the profile's name and a "Built in" badge; Edit and Delete for a custom profile, Copy for any;
// three tabs (System, Object and Field permissions), each with its own Save, which writes the
// tab's changes as record writes, one at a time, and stops at the first error. Every control that
// writes follows `/api/me`'s `objectPermissions`; the server decides either way.
import { ConfirmDialog } from '@kn/blocks';
import {
  type ApiClient,
  classifyError,
  fetchAllPages,
  filterParam,
  isApiError,
  type JsonApiResource,
  type ProfilesRecord,
  type QueryPair,
  recordPath,
  sortParam,
} from '@kn/sdk';
import { recordKeys, useApi, useRecord } from '@kn/sdk/react';
import {
  type CollectionSummary,
  type PageProps,
  useCollections,
  useMessages,
  useNavigation,
  usePermissions,
  useRouteTable,
} from '@kn/shell-api';
import {
  Badge,
  Button,
  Checkbox,
  Dialog,
  ErrorMessage,
  Field,
  Input,
  Label,
  NativeSelect,
  Page,
  PageHeader,
  Section,
  Skeleton,
  Switch,
  Tabs,
  TabsPanel,
  Textarea,
  useT,
} from '@kn/ui';
import { type QueryKey, useQuery, useQueryClient } from '@tanstack/react-query';
import { type ReactNode, useMemo, useState } from 'react';
import { SETUP_MESSAGES } from '../../messages.ts';
import { Misconfigured, text } from '../../parts.tsx';
import {
  ACTIONS,
  type Action,
  type CatalogEntry,
  copyWrites,
  FIELD_GRANTS,
  type Flags,
  fieldRows,
  fieldWrites,
  grantBody,
  groupCatalog,
  heldVia,
  NO_FLAGS,
  OBJECT_GRANTS,
  objectRows,
  objectWrites,
  PROFILES,
  SYSTEM_GRANTS,
  systemRows,
  systemWrites,
  toEntry,
  VISIBILITIES,
  type Visibility,
  type Write,
} from './grants.ts';

const LIST_ROUTE = 'core.profiles';
const DETAIL_ROUTE = 'core.profiles.detail';
type Tab = 'system' | 'object' | 'field';

const ACTION_LABEL: Readonly<Record<Action, string>> = {
  canRead: 'core.profiles.read',
  canCreate: 'core.profiles.create',
  canEdit: 'core.profiles.edit',
  canDelete: 'core.profiles.delete',
};

const VISIBILITY_LABEL: Readonly<Record<Visibility, string>> = {
  VISIBLE: 'core.profiles.visible',
  READ_ONLY: 'core.profiles.readOnly',
  HIDDEN: 'core.profiles.hidden',
};

/** Runs `writes` one at a time; the first error stops the rest and is thrown. */
async function run(client: ApiClient, writes: readonly Write[]): Promise<void> {
  for (const write of writes) {
    if (write.kind === 'create') {
      await client.post(recordPath(write.collection), write.body);
    } else if (write.kind === 'update') {
      await client.patch(recordPath(write.collection, write.id), write.body);
    } else {
      await client.delete(recordPath(write.collection, write.id));
    }
  }
}

/** A failed write as the tab shows it: the detail, with its pointer when it names one. */
function failureOf(error: unknown, fallback: string): string {
  if (!isApiError(error)) {
    return fallback;
  }
  const first = error.errors[0];
  const pointer = first?.source?.pointer;
  const detail = error.detail ?? fallback;
  return pointer === undefined ? detail : `${detail} (${pointer})`;
}

function useAll(collection: string, query: QueryPair[], enabled = true) {
  const client = useApi();
  const key: QueryKey = [
    ...recordKeys.collection(client.slug, collection),
    'list',
    'all-pages',
    ...query.map(([k, v]) => `${k}=${v}`),
  ];
  return useQuery({
    queryKey: key,
    enabled,
    queryFn: ({ signal }) => fetchAllPages<JsonApiResource>(client, recordPath(collection), query, { signal }),
  });
}

const grantsOf = (profile: string): QueryPair[] => [filterParam('profileId', 'eq', profile)];

function Busy(): ReactNode {
  return (
    <div aria-busy="true">
      <Skeleton className="h-32 w-full" />
    </div>
  );
}

function SaveBar({
  busy,
  disabled,
  failure,
  onSave,
}: {
  readonly busy: boolean;
  readonly disabled: boolean;
  readonly failure: string | null;
  readonly onSave: () => void;
}): ReactNode {
  const t = useT();
  return (
    <div className="flex flex-col gap-2">
      {failure === null ? null : <ErrorMessage title={t('core.profiles.saveFailed')} detail={failure} />}
      <div>
        <Button disabled={disabled || busy} aria-busy={busy || undefined} onClick={onSave}>
          {t('core.profiles.save')}
        </Button>
      </div>
    </div>
  );
}

/** Saves a tab: runs its writes, then re-reads the tab's grants. */
function useTabSave(collection: string) {
  const t = useT();
  const client = useApi();
  const queries = useQueryClient();
  const [busy, setBusy] = useState(false);
  const [failure, setFailure] = useState<string | null>(null);
  const save = async (writes: readonly Write[], after: () => void): Promise<void> => {
    setBusy(true);
    setFailure(null);
    try {
      await run(client, writes);
    } catch (error) {
      setFailure(failureOf(error, t('core.profiles.saveFailed')));
    } finally {
      await queries.invalidateQueries({ queryKey: recordKeys.collection(client.slug, collection) });
      after();
      setBusy(false);
    }
  };
  return { busy, failure, save };
}

// ---- System permissions ------------------------------------------------------------------------

function SystemTab({ profile, builtIn }: { readonly profile: string; readonly builtIn: boolean }): ReactNode {
  const t = useT();
  const permissions = usePermissions();
  const catalog = useAll('permissions', [sortParam('sortOrder')]);
  const grants = useAll(SYSTEM_GRANTS, grantsOf(profile));
  const [draft, setDraft] = useState<Set<string> | null>(null);
  const { busy, failure, save } = useTabSave(SYSTEM_GRANTS);
  const access = permissions.objectPermissions[SYSTEM_GRANTS];
  const writable = !builtIn && access?.canCreate !== false && access?.canDelete !== false;

  if (catalog.isPending || grants.isPending) {
    return <Busy />;
  }
  if (catalog.isError || grants.isError) {
    return <ErrorMessage detail={t('core.profiles.loadFailed')} />;
  }
  const rows = systemRows(grants.data);
  const checked = draft ?? new Set(rows.keys());
  const groups = groupCatalog(catalog.data.map(toEntry));
  const toggle = (name: string, on: boolean): void => {
    const next = new Set(checked);
    if (on) {
      next.add(name);
    } else {
      next.delete(name);
    }
    setDraft(next);
  };

  return (
    <div className="flex flex-col gap-4">
      {builtIn ? <p className="text-muted-fg text-sm">{t('core.profiles.builtInSystem')}</p> : null}
      {groups.map((group) => (
        <section key={group.category} className="flex flex-col gap-2">
          <h2 className="font-medium text-sm">{group.category}</h2>
          {group.entries.map((entry) => {
            const id = `system-${entry.name}`;
            return (
              <div key={entry.name} className="flex items-start gap-2">
                <Checkbox
                  id={id}
                  aria-describedby={entry.description === '' ? undefined : `${id}-help`}
                  checked={checked.has(entry.name)}
                  disabled={!writable}
                  onCheckedChange={(on) => toggle(entry.name, on === true)}
                />
                <div className="flex flex-col">
                  <Label htmlFor={id}>{entry.displayName}</Label>
                  {entry.description === '' ? null : (
                    <span id={`${id}-help`} className="text-muted-fg text-xs">
                      {entry.description}
                    </span>
                  )}
                </div>
              </div>
            );
          })}
        </section>
      ))}
      <SaveBar
        busy={busy}
        disabled={!writable || draft === null}
        failure={failure}
        onSave={() => void save(systemWrites(profile, rows, checked), () => setDraft(null))}
      />
    </div>
  );
}

// ---- Object permissions ------------------------------------------------------------------------

function ObjectTab({ profile }: { readonly profile: string }): ReactNode {
  const t = useT();
  const permissions = usePermissions();
  const collections = useCollections('all');
  const catalog = useAll('permissions', [sortParam('sortOrder')]);
  const system = useAll(SYSTEM_GRANTS, grantsOf(profile));
  const grants = useAll(OBJECT_GRANTS, grantsOf(profile));
  const [showSystem, setShowSystem] = useState(false);
  const [draft, setDraft] = useState<Map<string, Flags>>(new Map());
  const { busy, failure, save } = useTabSave(OBJECT_GRANTS);
  const access = permissions.objectPermissions[OBJECT_GRANTS];
  const writable = access?.canCreate !== false && access?.canEdit !== false && access?.canDelete !== false;

  if (collections.isPending || catalog.isPending || system.isPending || grants.isPending) {
    return <Busy />;
  }
  if (collections.isError || catalog.isError || system.isError || grants.isError) {
    return <ErrorMessage detail={t('core.profiles.loadFailed')} />;
  }
  const rows = objectRows(grants.data);
  const entries: CatalogEntry[] = catalog.data.map(toEntry);
  const held = new Set(systemRows(system.data).keys());
  const shown: CollectionSummary[] = [...collections.data]
    .filter((c) => showSystem || !c.systemCollection)
    .sort(
      (a, b) => Number(a.systemCollection) - Number(b.systemCollection) || a.displayName.localeCompare(b.displayName),
    );
  const flagsFor = (collection: string): Flags => draft.get(collection) ?? rows.get(collection)?.flags ?? NO_FLAGS;
  const set = (collection: string, action: Action, on: boolean): void => {
    const next = new Map(draft);
    next.set(collection, { ...flagsFor(collection), [action]: on });
    setDraft(next);
  };

  return (
    <div className="flex flex-col gap-4">
      <div className="flex items-center gap-2">
        <Switch id="object-show-system" checked={showSystem} onCheckedChange={setShowSystem} />
        <Label htmlFor="object-show-system">{t('core.profiles.showSystem')}</Label>
      </div>
      <table className="w-full text-left text-sm">
        <thead className="text-muted-fg">
          <tr>
            <th className="py-2 pr-4 font-medium">{t('core.profiles.collection')}</th>
            {ACTIONS.map((action) => (
              <th key={action} className="py-2 pr-4 font-medium">
                {t(ACTION_LABEL[action])}
              </th>
            ))}
          </tr>
        </thead>
        <tbody>
          {shown.map((collection) => {
            const flags = flagsFor(collection.id);
            return (
              <tr key={collection.id} className="border-border border-t">
                <td className="py-2 pr-4">{collection.displayName}</td>
                {ACTIONS.map((action) => {
                  const via = collection.systemCollection ? null : heldVia(action, held, entries);
                  return (
                    <td key={action} className="py-2 pr-4">
                      <span className="flex items-center gap-2">
                        <Checkbox
                          aria-label={`${collection.displayName}: ${t(ACTION_LABEL[action])}`}
                          checked={flags[action]}
                          disabled={!writable}
                          onCheckedChange={(on) => set(collection.id, action, on === true)}
                        />
                        {via === null ? null : (
                          <span className="text-muted-fg text-xs">
                            {t('core.profiles.from', { permission: via.displayName })}
                          </span>
                        )}
                      </span>
                    </td>
                  );
                })}
              </tr>
            );
          })}
        </tbody>
      </table>
      <SaveBar
        busy={busy}
        disabled={!writable || draft.size === 0}
        failure={failure}
        onSave={() => void save(objectWrites(profile, rows, draft), () => setDraft(new Map()))}
      />
    </div>
  );
}

// ---- Field permissions -------------------------------------------------------------------------

function FieldTab({ profile }: { readonly profile: string }): ReactNode {
  const t = useT();
  const permissions = usePermissions();
  const collections = useCollections('all');
  const [collection, setCollection] = useState('');
  const fields = useAll(
    'fields',
    [filterParam('collectionId', 'eq', collection), sortParam('fieldOrder')],
    collection !== '',
  );
  const grants = useAll(FIELD_GRANTS, grantsOf(profile));
  const [draft, setDraft] = useState<Map<string, Visibility>>(new Map());
  const { busy, failure, save } = useTabSave(FIELD_GRANTS);
  const access = permissions.objectPermissions[FIELD_GRANTS];
  const writable = access?.canCreate !== false && access?.canEdit !== false && access?.canDelete !== false;

  if (collections.isPending || grants.isPending) {
    return <Busy />;
  }
  if (collections.isError || grants.isError) {
    return <ErrorMessage detail={t('core.profiles.loadFailed')} />;
  }
  const rows = fieldRows(grants.data);
  const sorted = [...collections.data].sort(
    (a, b) => Number(a.systemCollection) - Number(b.systemCollection) || a.displayName.localeCompare(b.displayName),
  );
  const visibilityFor = (field: string): Visibility => draft.get(field) ?? rows.get(field)?.visibility ?? 'VISIBLE';

  return (
    <div className="flex flex-col gap-4">
      <Field id="field-collection" label={t('core.profiles.collection')} className="max-w-sm">
        {(aria) => (
          <NativeSelect {...aria} value={collection} onChange={(event) => setCollection(event.target.value)}>
            <option value="">{t('core.profiles.chooseCollection')}</option>
            {sorted.map((c) => (
              <option key={c.id} value={c.id}>
                {c.displayName}
              </option>
            ))}
          </NativeSelect>
        )}
      </Field>
      {collection === '' ? null : fields.isPending ? (
        <Busy />
      ) : fields.isError ? (
        <ErrorMessage detail={t('core.profiles.loadFailed')} />
      ) : (
        <table className="w-full text-left text-sm">
          <thead className="text-muted-fg">
            <tr>
              <th className="py-2 pr-4 font-medium">{t('core.profiles.field')}</th>
              <th className="py-2 font-medium">{t('core.profiles.visibility')}</th>
            </tr>
          </thead>
          <tbody>
            {fields.data.map((field) => {
              const label = text(field.attributes.displayName) ?? text(field.attributes.name) ?? field.id;
              return (
                <tr key={field.id} className="border-border border-t">
                  <td className="py-2 pr-4">{label}</td>
                  <td className="py-2">
                    <NativeSelect
                      aria-label={t('core.profiles.visibilityOf', { field: label })}
                      value={visibilityFor(field.id)}
                      disabled={!writable}
                      onChange={(event) => {
                        const next = new Map(draft);
                        next.set(field.id, VISIBILITIES.find((v) => v === event.target.value) ?? 'VISIBLE');
                        setDraft(next);
                      }}
                    >
                      {VISIBILITIES.map((v) => (
                        <option key={v} value={v}>
                          {t(VISIBILITY_LABEL[v])}
                        </option>
                      ))}
                    </NativeSelect>
                  </td>
                </tr>
              );
            })}
          </tbody>
        </table>
      )}
      <SaveBar
        busy={busy}
        disabled={!writable || draft.size === 0}
        failure={failure}
        onSave={() => void save(fieldWrites(profile, rows, draft), () => setDraft(new Map()))}
      />
    </div>
  );
}

// ---- Edit and Copy dialogs ---------------------------------------------------------------------

function EditDialog({
  open,
  onOpenChange,
  profile,
}: {
  readonly open: boolean;
  readonly onOpenChange: (open: boolean) => void;
  readonly profile: ProfilesRecord;
}): ReactNode {
  const t = useT();
  const client = useApi();
  const queries = useQueryClient();
  const [name, setName] = useState(text(profile.attributes.name) ?? '');
  const [description, setDescription] = useState(text(profile.attributes.description) ?? '');
  const [busy, setBusy] = useState(false);
  const [failure, setFailure] = useState<string | null>(null);
  const submit = async (): Promise<void> => {
    setBusy(true);
    setFailure(null);
    try {
      await client.patch(
        recordPath(PROFILES, profile.id),
        grantBody(PROFILES, { name: name.trim(), description }, {}, profile.id),
      );
      await queries.invalidateQueries({ queryKey: recordKeys.collection(client.slug, PROFILES) });
      onOpenChange(false);
    } catch (error) {
      setFailure(failureOf(error, t('core.profiles.saveFailed')));
    } finally {
      setBusy(false);
    }
  };
  return (
    <Dialog
      open={open}
      onOpenChange={onOpenChange}
      title={t('core.profiles.editTitle')}
      footer={
        <Button disabled={busy || name.trim() === ''} aria-busy={busy || undefined} onClick={() => void submit()}>
          {t('core.profiles.save')}
        </Button>
      }
    >
      <div className="flex flex-col gap-4">
        {failure === null ? null : <ErrorMessage title={t('core.profiles.saveFailed')} detail={failure} />}
        <Field id="profile-edit-name" label={t('core.profiles.name')} required>
          {(aria) => <Input {...aria} value={name} onChange={(event) => setName(event.target.value)} />}
        </Field>
        <Field id="profile-edit-description" label={t('core.profiles.description')}>
          {(aria) => (
            <Textarea {...aria} value={description} onChange={(event) => setDescription(event.target.value)} />
          )}
        </Field>
      </div>
    </Dialog>
  );
}

function CopyDialog({
  open,
  onOpenChange,
  profile,
}: {
  readonly open: boolean;
  readonly onOpenChange: (open: boolean) => void;
  readonly profile: ProfilesRecord;
}): ReactNode {
  const t = useT();
  const client = useApi();
  const queries = useQueryClient();
  const navigation = useNavigation();
  const source = text(profile.attributes.name) ?? profile.id;
  const [name, setName] = useState(t('core.profiles.copyOf', { name: source }));
  const [busy, setBusy] = useState(false);
  const [failure, setFailure] = useState<string | null>(null);
  const submit = async (): Promise<void> => {
    setBusy(true);
    setFailure(null);
    let copy: string | null = null;
    try {
      const created = await client.post<{ data: JsonApiResource }>(
        recordPath(PROFILES),
        grantBody(PROFILES, {
          name: name.trim(),
          ...(text(profile.attributes.description) === null ? {} : { description: profile.attributes.description }),
        }),
      );
      copy = created.data.data.id;
      const filter = [filterParam('profileId', 'eq', profile.id)];
      const [system, objects, fields] = await Promise.all([
        fetchAllPages<JsonApiResource>(client, recordPath(SYSTEM_GRANTS), filter),
        fetchAllPages<JsonApiResource>(client, recordPath(OBJECT_GRANTS), filter),
        fetchAllPages<JsonApiResource>(client, recordPath(FIELD_GRANTS), filter),
      ]);
      await run(client, copyWrites(copy, system, objects, fields));
      onOpenChange(false);
      navigation.navigate(DETAIL_ROUTE, { id: copy });
    } catch (error) {
      // C6: a partial copy keeps what was written; the error is shown as Save shows it.
      setFailure(failureOf(error, t('core.profiles.copyFailed')));
    } finally {
      await queries.invalidateQueries({ queryKey: recordKeys.collection(client.slug, PROFILES) });
      setBusy(false);
    }
  };
  return (
    <Dialog
      open={open}
      onOpenChange={onOpenChange}
      title={t('core.profiles.copyTitle')}
      description={t('core.profiles.copyDescription', { name: source })}
      footer={
        <Button disabled={busy || name.trim() === ''} aria-busy={busy || undefined} onClick={() => void submit()}>
          {t('core.profiles.copy')}
        </Button>
      }
    >
      <div className="flex flex-col gap-4">
        {failure === null ? null : <ErrorMessage title={t('core.profiles.copyFailed')} detail={failure} />}
        <Field id="profile-copy-name" label={t('core.profiles.name')} required>
          {(aria) => <Input {...aria} value={name} onChange={(event) => setName(event.target.value)} />}
        </Field>
      </div>
    </Dialog>
  );
}

// ---- The page ----------------------------------------------------------------------------------

export function ProfileEditor(props: PageProps): ReactNode {
  const t = useT();
  useMessages(SETUP_MESSAGES);
  const route = useRouteTable().current?.name ?? '';
  const navigation = useNavigation();
  const permissions = usePermissions();
  const id = text(props.id);
  const profile = useRecord(PROFILES, id ?? '', { enabled: id !== null });
  const [tab, setTab] = useState<Tab>('system');
  const [dialog, setDialog] = useState<'edit' | 'copy' | 'delete' | null>(null);
  const [dialogKey, setDialogKey] = useState(0);
  const [notice, setNotice] = useState<string | null>(null);
  const client = useApi();
  const access = permissions.objectPermissions[PROFILES];
  const tabs = useMemo(
    () => [
      { value: 'system', label: t('core.profiles.systemTab') },
      { value: 'object', label: t('core.profiles.objectTab') },
      { value: 'field', label: t('core.profiles.fieldTab') },
    ],
    [t],
  );

  if (id === null) {
    return <Misconfigured route={route} />;
  }
  if (profile.isPending) {
    return (
      <Page testId="profile-editor-page" aria-busy="true">
        <Skeleton className="h-8 w-64" />
        <Skeleton className="h-48 w-full" />
      </Page>
    );
  }
  if (profile.isError) {
    const kind = classifyError(profile.error);
    return (
      <Page testId="profile-editor-page">
        <ErrorMessage
          detail={
            kind === 'not-found' ? t('core.profiles.notFound') : isApiError(profile.error) ? profile.error.detail : null
          }
          onRetry={() => void profile.refetch()}
          retryLabel={t('ui.error.retry')}
        />
      </Page>
    );
  }

  const record = profile.data.record;
  const name = text(record.attributes.name) ?? id;
  const description = text(record.attributes.description);
  const builtIn = record.attributes.isSystem === true;
  const open = (which: 'edit' | 'copy' | 'delete'): void => {
    setDialogKey((key) => key + 1);
    setDialog(which);
  };
  const close = (isOpen: boolean): void => {
    if (!isOpen) {
      setDialog(null);
    }
  };

  return (
    <Page testId="profile-editor-page">
      <PageHeader
        title={name}
        description={
          <span className="flex flex-col gap-1">
            {builtIn ? (
              <span>
                <Badge tone="primary">{t('core.profiles.builtIn')}</Badge>
              </span>
            ) : null}
            {description === null ? null : <span>{description}</span>}
          </span>
        }
        actions={
          <div className="flex gap-2">
            {builtIn || access?.canEdit === false ? null : (
              <Button variant="secondary" onClick={() => open('edit')}>
                {t('core.profiles.editAction')}
              </Button>
            )}
            {access?.canCreate === false ? null : (
              <Button variant="secondary" onClick={() => open('copy')}>
                {t('core.profiles.copy')}
              </Button>
            )}
            {builtIn || access?.canDelete === false ? null : (
              <Button variant="danger" onClick={() => open('delete')}>
                {t('core.profiles.deleteAction')}
              </Button>
            )}
          </div>
        }
      />
      {notice === null ? null : <ErrorMessage detail={notice} />}
      <Tabs value={tab} onValueChange={(value) => setTab(value as Tab)} label={t('core.profiles.tabs')} tabs={tabs}>
        <TabsPanel value="system">
          <Section title={t('core.profiles.systemTab')}>
            <SystemTab profile={id} builtIn={builtIn} />
          </Section>
        </TabsPanel>
        <TabsPanel value="object">
          <Section title={t('core.profiles.objectTab')}>
            <ObjectTab profile={id} />
          </Section>
        </TabsPanel>
        <TabsPanel value="field">
          <Section title={t('core.profiles.fieldTab')}>
            <FieldTab profile={id} />
          </Section>
        </TabsPanel>
      </Tabs>
      <EditDialog key={`edit-${dialogKey}`} open={dialog === 'edit'} onOpenChange={close} profile={record} />
      <CopyDialog key={`copy-${dialogKey}`} open={dialog === 'copy'} onOpenChange={close} profile={record} />
      <ConfirmDialog
        open={dialog === 'delete'}
        onOpenChange={close}
        title={t('core.profiles.deleteTitle')}
        description={t('core.profiles.deleteDescription', { name })}
        onConfirm={async () => {
          try {
            await client.delete(recordPath(PROFILES, id));
          } catch (error) {
            // R7: a profile its users hold is not deleted.
            if (isApiError(error) && error.code === 'REFERENCED_RECORD') {
              setNotice(t('core.profiles.held'));
              return;
            }
            throw error;
          }
          navigation.navigate(LIST_ROUTE);
        }}
      />
    </Page>
  );
}
