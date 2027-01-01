// `kn.grant-matrix` (spec p2/41, was the profile editor's three tabs; kn-dev spec p2/04 → The shell,
// R13, R16, C5): one profile's grants of one `scope`, `system`, `object` or `field`, with its save
// bar. `profile` is bound to the record's id. Save writes the scope's changes as record writes, one
// at a time, and stops at the first error. Every control that writes follows `/api/me`'s
// `objectPermissions`; the server decides either way. In draft mode (`mode: draft`, inside
// `kn.collection-wizard`) it lists the profiles with the four object flags for the collection being created,
// kept in the wizard's draft; the wizard's submit action writes them (R15).
import type { ViewComponentProps } from '@kn/blocks/view-runtime';
import {
  type ApiClient,
  fetchAllPages,
  filterParam,
  isApiError,
  type JsonApiResource,
  type QueryPair,
  recordPath,
  sortParam,
} from '@kn/sdk';
import { recordKeys, useApi, useRecord } from '@kn/sdk/react';
import { type CollectionSummary, useCollections, usePermissions } from '@kn/shell-api';
import { Button, Checkbox, ErrorMessage, Field, Label, NativeSelect, Skeleton, Switch, useT } from '@kn/ui';
import { type QueryKey, useQuery, useQueryClient } from '@tanstack/react-query';
import { type ReactNode, useEffect, useState } from 'react';
import {
  ACTIONS,
  type Action,
  type CatalogEntry,
  FIELD_GRANTS,
  type Flags,
  fieldRows,
  fieldWrites,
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
} from '../../../core/profiles/grants.ts';
import { text } from '../props.ts';
import { ACTION_LABEL } from '../wizard/CollectionReview.tsx';
import { useWizard } from '../wizard/context.tsx';

const VISIBILITY_LABEL: Readonly<Record<Visibility, string>> = {
  VISIBLE: 'core.profiles.visible',
  READ_ONLY: 'core.profiles.readOnly',
  HIDDEN: 'core.profiles.hidden',
};

/** Runs `writes` one at a time; the first error stops the rest and is thrown. */
export async function run(client: ApiClient, writes: readonly Write[]): Promise<void> {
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
export function failureOf(error: unknown, fallback: string): string {
  if (!isApiError(error)) {
    return fallback;
  }
  const first = error.errors[0];
  const pointer = first?.source?.pointer;
  const detail = error.detail ?? fallback;
  return pointer === undefined ? detail : `${detail} (${pointer})`;
}

export function useAll(collection: string, query: QueryPair[], enabled = true) {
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
                          aria-label={t('core.profiles.flagLabel', {
                            name: collection.displayName,
                            action: t(ACTION_LABEL[action]),
                          })}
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

// ---- Draft mode: the wizard's Authorization step ------------------------------------------------

const profileName = (profile: JsonApiResource): string => text(profile.attributes.name) ?? profile.id;

function DraftGrants(): ReactNode {
  const t = useT();
  const client = useApi();
  const wizard = useWizard();
  const profiles = useQuery({
    queryKey: [...recordKeys.collection(client.slug, PROFILES), 'list', 'all-pages', 'by-name'],
    queryFn: ({ signal }) =>
      fetchAllPages<JsonApiResource>(client, recordPath(PROFILES), [sortParam('name')], { signal }),
  });
  const update = wizard?.update;
  // The draft says a grant step is in the wizard, so the review lists the profiles given access.
  useEffect(() => update?.((draft) => (draft.grants === undefined ? { ...draft, grants: {} } : draft)), [update]);
  if (wizard === null) {
    return null;
  }
  const grants = wizard.draft.grants ?? {};
  const setGrant = (profile: JsonApiResource, action: Action, on: boolean): void =>
    wizard.update((draft) => {
      const current = draft.grants?.[profile.id]?.flags ?? NO_FLAGS;
      return {
        ...draft,
        grants: {
          ...draft.grants,
          [profile.id]: { name: profileName(profile), flags: { ...current, [action]: on } },
        },
      };
    });
  return (
    <div data-testid="wizard-authorization-step" className="flex flex-col gap-4">
      <p className="text-muted-fg text-sm">{t('core.wizard.authorization.description')}</p>
      {profiles.isPending ? (
        <Busy />
      ) : profiles.isError ? (
        <ErrorMessage
          detail={t('core.profiles.loadFailed')}
          onRetry={() => void profiles.refetch()}
          retryLabel={t('ui.error.retry')}
        />
      ) : (
        <table className="w-full text-left text-sm">
          <thead className="text-muted-fg">
            <tr>
              <th className="py-2 pr-4 font-medium">{t('core.wizard.authorization.profile')}</th>
              {ACTIONS.map((action) => (
                <th key={action} className="py-2 pr-4 font-medium">
                  {t(ACTION_LABEL[action])}
                </th>
              ))}
            </tr>
          </thead>
          <tbody>
            {profiles.data.map((profile) => {
              const flags: Flags = grants[profile.id]?.flags ?? NO_FLAGS;
              const name = profileName(profile);
              return (
                <tr key={profile.id} className="border-border border-t">
                  <td className="py-2 pr-4">{name}</td>
                  {ACTIONS.map((action) => (
                    <td key={action} className="py-2 pr-4">
                      <Checkbox
                        aria-label={t('core.profiles.flagLabel', { name, action: t(ACTION_LABEL[action]) })}
                        checked={flags[action]}
                        onCheckedChange={(on) => setGrant(profile, action, on === true)}
                      />
                    </td>
                  ))}
                </tr>
              );
            })}
          </tbody>
        </table>
      )}
    </div>
  );
}

// ---- The block ---------------------------------------------------------------------------------

function RecordGrants({ profile, scope }: { readonly profile: string; readonly scope: unknown }): ReactNode {
  const t = useT();
  const record = useRecord(PROFILES, profile);
  if (record.isPending) {
    return <Busy />;
  }
  if (record.isError) {
    return (
      <ErrorMessage
        detail={isApiError(record.error) ? record.error.detail : t('core.profiles.loadFailed')}
        onRetry={() => void record.refetch()}
        retryLabel={t('ui.error.retry')}
      />
    );
  }
  const builtIn = record.data.record.attributes.isSystem === true;
  switch (scope) {
    case 'object':
      return <ObjectTab profile={profile} />;
    case 'field':
      return <FieldTab profile={profile} />;
    default:
      return <SystemTab profile={profile} builtIn={builtIn} />;
  }
}

export function GrantMatrix({ props }: ViewComponentProps): ReactNode {
  if (props.mode === 'draft') {
    return <DraftGrants />;
  }
  const profile = text(props.profile);
  return profile === null ? null : <RecordGrants profile={profile} scope={props.scope} />;
}
