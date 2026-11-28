// The profile actions (spec p2/41; kn-dev spec p2/04 → The shell, R13, C5, C6): `core.profiles.edit`
// (name and description) and `core.profiles.copy` (a custom profile with the source's grants as its
// own rows; a partial copy keeps what was written), placed by `actions` on `kn.record-detail`, and
// `kn.profile-header`, which shows the profile's name, its "Built in" badge and description, and
// opens the same dialogs, plus Delete, from buttons: Edit and Delete for a custom profile, Copy for
// any. Every control follows `/api/me`'s `objectPermissions`; the server decides either way.

import type { RecordActionProps } from '@kn/blocks';
import type { ViewComponentProps } from '@kn/blocks/view-runtime';
import { fetchAllPages, filterParam, isApiError, type JsonApiResource, type ProfilesRecord, recordPath } from '@kn/sdk';
import { recordKeys, useApi, useRecord } from '@kn/sdk/react';
import { useNavigation, usePermissions, useRouteTable } from '@kn/shell-api';
import { Badge, Button, Dialog, ErrorMessage, Field, Input, PageHeader, Skeleton, Textarea, useT } from '@kn/ui';
import { useQueryClient } from '@tanstack/react-query';
import { type ReactNode, useState } from 'react';
import {
  copyWrites,
  FIELD_GRANTS,
  grantBody,
  OBJECT_GRANTS,
  PROFILES,
  SYSTEM_GRANTS,
} from '../../../core/profiles/grants.ts';
import { parentRoute } from '../collections/actions.tsx';
import { PrivilegedConfirm } from '../confirm.tsx';
import { text } from '../props.ts';
import { failureOf, run } from './GrantMatrix.tsx';

export function EditDialog({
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

export function CopyDialog({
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
  // The copy opens on the page the source is on: the same route, the copy's id.
  const current = useRouteTable().current?.name;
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
      if (current !== undefined) {
        navigation.navigate(current, { id: copy });
      }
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

/** `core.profiles.edit`: the edit dialog over the detail's record. */
export function ProfileEditAction({ record, close }: RecordActionProps): ReactNode {
  return (
    <EditDialog
      open
      onOpenChange={(open) => (open ? undefined : close())}
      profile={record as unknown as ProfilesRecord}
    />
  );
}

/** `core.profiles.copy`: the copy dialog over the detail's record. */
export function ProfileCopyAction({ record, close }: RecordActionProps): ReactNode {
  return (
    <CopyDialog
      open
      onOpenChange={(open) => (open ? undefined : close())}
      profile={record as unknown as ProfilesRecord}
    />
  );
}

type Open = 'edit' | 'copy' | 'delete' | null;

/** `kn.profile-header`: the profile `profile`'s name and badge, and Edit, Copy and Delete. */
export function ProfileHeader({ props }: ViewComponentProps): ReactNode {
  const t = useT();
  const client = useApi();
  const navigation = useNavigation();
  const table = useRouteTable();
  const permissions = usePermissions();
  const id = text(props.profile) ?? '';
  const profile = useRecord(PROFILES, id, { enabled: id !== '' });
  const [dialog, setDialog] = useState<Open>(null);
  const [dialogKey, setDialogKey] = useState(0);
  const [notice, setNotice] = useState<string | null>(null);
  if (profile.data === undefined) {
    return profile.isError ? (
      <ErrorMessage
        detail={isApiError(profile.error) ? profile.error.detail : t('core.profiles.notFound')}
        onRetry={() => void profile.refetch()}
        retryLabel={t('ui.error.retry')}
      />
    ) : (
      <Skeleton className="h-8 w-64" />
    );
  }
  const record = profile.data.record;
  const name = text(record.attributes.name) ?? id;
  const description = text(record.attributes.description);
  const builtIn = record.attributes.isSystem === true;
  const access = permissions.objectPermissions[PROFILES];
  const open = (which: Open): void => {
    setDialogKey((key) => key + 1);
    setDialog(which);
  };
  const close = (isOpen: boolean): void => {
    if (!isOpen) {
      setDialog(null);
    }
  };
  return (
    <div data-testid="profile-editor-page" className="flex flex-col gap-2">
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
      <EditDialog key={`edit-${dialogKey}`} open={dialog === 'edit'} onOpenChange={close} profile={record} />
      <CopyDialog key={`copy-${dialogKey}`} open={dialog === 'copy'} onOpenChange={close} profile={record} />
      <PrivilegedConfirm
        open={dialog === 'delete'}
        onOpenChange={close}
        title={t('core.profiles.deleteTitle')}
        description={t('core.profiles.deleteDescription', { name })}
        target={name}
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
          const list = parentRoute(table.rows, table.current);
          if (list !== undefined) {
            navigation.navigate(list);
          }
        }}
      />
    </div>
  );
}
