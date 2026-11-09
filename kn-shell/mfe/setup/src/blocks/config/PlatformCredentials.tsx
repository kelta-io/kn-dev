// `kn.platform-credentials` (kn-dev spec p3/05 C11, C21): the platform's vault for a platform
// admin, over `/api/admin/platform-credentials` (session-only routes: a PAT is refused at the edge).
// Lists, tests and deletes the platform's credentials; creating and editing one is
// `kn.credential-editor`'s form (`CredentialForm`), with the types whose `scopes` hold `platform`.
import type { ViewComponentProps } from '@kn/blocks/view-runtime';
import { useApi } from '@kn/sdk/react';
import {
  AlertDialog,
  Badge,
  Button,
  EmptyState,
  ErrorMessage,
  Page,
  PageHeader,
  Skeleton,
  Table,
  TableCell,
  TableHeaderCell,
  TableRow,
  useT,
} from '@kn/ui';
import { useQuery, useQueryClient } from '@tanstack/react-query';
import { type ReactNode, useState } from 'react';
import { PLATFORM_CREDENTIALS } from '../../api.ts';
import { CredentialTestDialog, PLATFORM_TESTS } from '../../core/credentialTest.tsx';
import {
  type Credential,
  CredentialForm,
  LastTest,
  labelOf,
  RESOURCES,
  useCredentialTypes,
  writeFailure,
} from './CredentialEditor.tsx';

interface CredentialPage {
  readonly data: readonly Credential[];
  readonly links?: { readonly next?: string | null };
}

const PATH = RESOURCES[PLATFORM_CREDENTIALS].path;
const PAGE_SIZE = 50;
const LIST_KEY = 'admin-platform-credentials';

export function PlatformCredentials(_: ViewComponentProps): ReactNode {
  const t = useT();
  const api = useApi();
  const queries = useQueryClient();
  const [page, setPage] = useState(1);
  const [editor, setEditor] = useState<{ readonly editing: Credential | null } | null>(null);
  const [testing, setTesting] = useState<Credential | null>(null);
  const [deleting, setDeleting] = useState<Credential | null>(null);
  const [deleteFailure, setDeleteFailure] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [notice, setNotice] = useState<string | null>(null);
  const credentials = useQuery({
    queryKey: [LIST_KEY, page],
    queryFn: async ({ signal }) =>
      (
        await api.get<CredentialPage>(PATH, {
          signal,
          query: { 'page[number]': String(page), 'page[size]': String(PAGE_SIZE) },
        })
      ).data,
  });
  const types = useCredentialTypes();
  const platformTypes = (types.data ?? []).filter((entry) => entry.scopes.includes('platform'));
  const typeName = (key: string): string => types.data?.find((entry) => entry.key === key)?.displayName ?? key;
  const refresh = () => void queries.invalidateQueries({ queryKey: [LIST_KEY] });
  const remove = async (credential: Credential) => {
    setBusy(true);
    setDeleteFailure(null);
    try {
      await api.delete(`${PATH}/${encodeURIComponent(credential.id)}`);
      setDeleting(null);
      setNotice('core.platformCredentials.deleted');
      refresh();
    } catch (error) {
      setDeleteFailure(writeFailure(error).key);
    } finally {
      setBusy(false);
    }
  };
  const failed = credentials.isError || types.isError;
  return (
    <Page testId="platform-credentials">
      <PageHeader
        title={t('core.platformCredentials.title')}
        description={t('core.platformCredentials.description')}
        actions={
          editor === null && !failed && platformTypes.length > 0 ? (
            <Button onClick={() => setEditor({ editing: null })} testId="platform-credential-new">
              {t('core.platformCredentials.create')}
            </Button>
          ) : null
        }
      />
      {notice === null ? null : (
        <p role="status" data-testid="platform-credential-notice">
          {t(notice)}
        </p>
      )}
      {credentials.isPending || types.isPending ? <Skeleton /> : null}
      {failed ? (
        <ErrorMessage
          title={t('core.platformCredentials.error')}
          onRetry={() => {
            void credentials.refetch();
            void types.refetch();
          }}
          testId="error-message"
        />
      ) : null}
      {editor === null || types.data === undefined ? null : (
        <CredentialForm
          key={editor.editing?.id ?? 'new'}
          resource={PLATFORM_CREDENTIALS}
          types={types.data}
          editing={editor.editing}
          onCancel={() => setEditor(null)}
          onSaved={({ secretCleared }) => {
            setEditor(null);
            setNotice(secretCleared ? 'core.credentialEditor.secretCleared' : 'core.credentialEditor.saved');
            refresh();
          }}
        />
      )}
      {!failed && credentials.data?.data.length === 0 ? (
        <EmptyState title={t('core.platformCredentials.empty')} testId="empty-state" />
      ) : null}
      {failed || credentials.data === undefined || credentials.data.data.length === 0 ? null : (
        <Table aria-label={t('core.platformCredentials.title')}>
          <thead>
            <TableRow>
              <TableHeaderCell>{t('core.platformCredentials.name')}</TableHeaderCell>
              <TableHeaderCell>{t('core.platformCredentials.type')}</TableHeaderCell>
              <TableHeaderCell>{t('core.platformCredentials.secret')}</TableHeaderCell>
              <TableHeaderCell>{t('core.platformCredentials.lastTest')}</TableHeaderCell>
              <TableHeaderCell>{t('core.platformCredentials.active')}</TableHeaderCell>
              <TableHeaderCell>{t('core.platformCredentials.actions')}</TableHeaderCell>
            </TableRow>
          </thead>
          <tbody>
            {credentials.data.data.map((credential) => (
              <TableRow key={credential.id} data-testid="platform-credential-row" data-credential-id={credential.id}>
                <TableCell>
                  <span className="grid">
                    <span>{labelOf(credential)}</span>
                    <code>{credential.attributes.name}</code>
                  </span>
                </TableCell>
                <TableCell>{typeName(credential.attributes.credentialType)}</TableCell>
                <TableCell>
                  <Badge tone={credential.attributes.secretSet ? 'success' : 'warning'}>
                    {t(
                      credential.attributes.secretSet
                        ? 'core.platformCredentials.secretSet'
                        : 'core.platformCredentials.noSecret',
                    )}
                  </Badge>
                </TableCell>
                <TableCell>
                  <LastTest credential={credential} />
                </TableCell>
                <TableCell>
                  {t(credential.attributes.active ? 'core.platformCredentials.yes' : 'core.platformCredentials.no')}
                </TableCell>
                <TableCell>
                  <div className="flex flex-wrap gap-1">
                    <Button
                      size="sm"
                      variant="secondary"
                      onClick={() => {
                        setNotice(null);
                        setEditor({ editing: credential });
                      }}
                    >
                      {t('core.platformCredentials.edit')}
                    </Button>
                    <Button size="sm" variant="secondary" onClick={() => setTesting(credential)}>
                      {t('core.credentialTest.action')}
                    </Button>
                    <Button
                      size="sm"
                      variant="danger"
                      onClick={() => {
                        setDeleteFailure(null);
                        setDeleting(credential);
                      }}
                    >
                      {t('core.platformCredentials.delete')}
                    </Button>
                  </div>
                </TableCell>
              </TableRow>
            ))}
          </tbody>
        </Table>
      )}
      <div className="flex gap-2">
        <Button variant="secondary" disabled={page === 1} onClick={() => setPage(page - 1)}>
          {t('core.platformCredentials.previous')}
        </Button>
        <Button
          variant="secondary"
          disabled={(credentials.data?.links?.next ?? null) === null}
          onClick={() => setPage(page + 1)}
        >
          {t('core.platformCredentials.next')}
        </Button>
      </div>
      {testing === null ? null : (
        <CredentialTestDialog
          target={PLATFORM_TESTS}
          credential={{ type: PLATFORM_CREDENTIALS, id: testing.id }}
          label={labelOf(testing)}
          close={() => setTesting(null)}
          onTested={refresh}
        />
      )}
      <AlertDialog
        open={deleting !== null}
        onOpenChange={(open) => {
          if (!open) setDeleting(null);
        }}
        title={t('core.platformCredentials.deleteTitle', { name: deleting === null ? '' : labelOf(deleting) })}
        description={t('core.platformCredentials.deleteBody')}
        confirmLabel={t('core.platformCredentials.delete')}
        cancelLabel={t('core.platformCredentials.cancel')}
        tone="danger"
        busy={busy}
        onConfirm={() => {
          if (deleting !== null) void remove(deleting);
        }}
        testId="platform-credential-delete-dialog"
      >
        {deleteFailure === null ? null : <ErrorMessage title={t(deleteFailure)} testId="error-message" />}
      </AlertDialog>
    </Page>
  );
}
