// History (spec p2/19 R6, p2/35 R17): versions newest first, the difference from the current
// version, and revert as a new version under `If-Match`. Unsaved work is asked about first.
import { ConfirmDialog } from '@kn/blocks';
import { useApi } from '@kn/sdk/react';
import { Button, Dialog, ErrorMessage, Skeleton, useT } from '@kn/ui';
import { useQuery } from '@tanstack/react-query';
import { type ReactNode, useState } from 'react';
import { useBuilder, useBuilderStore } from './context.tsx';

interface Version {
  readonly id: string;
  readonly attributes: {
    readonly versionNumber: number;
    readonly changeType: string;
    readonly changedFields: readonly string[];
    readonly createdAt: string;
  };
}

interface Change {
  readonly field: string;
}

function VersionDiff({ path, version }: { readonly path: `/api/${string}`; readonly version: number }): ReactNode {
  const t = useT();
  const api = useApi();
  const diff = useQuery({
    queryKey: ['builder-diff', path, version],
    queryFn: async ({ signal }) =>
      (
        await api.get<{ readonly data: { readonly attributes: { readonly changes: readonly Change[] } } }>(
          `${path}/_diff`,
          { signal, query: { fromVersion: String(version), toVersion: 'current' } },
        )
      ).data.data.attributes.changes,
  });
  if (diff.isPending) {
    return <Skeleton />;
  }
  if (diff.isError) {
    return <ErrorMessage>{t('core.builder.historyError')}</ErrorMessage>;
  }
  return <p className="text-xs">{diff.data.map((change) => change.field).join(', ') || t('core.builder.noChange')}</p>;
}

export function HistoryPanel(): ReactNode {
  const t = useT();
  const api = useApi();
  const store = useBuilderStore();
  const open = useBuilder((state) => state.panel === 'history');
  const row = useBuilder((state) => state.row);
  const dirty = useBuilder((state) => store.dirty(state));
  const [reverting, setReverting] = useState<number | null>(null);
  const [comparing, setComparing] = useState<number | null>(null);
  const path = `/api/ui-views/${row?.id ?? ''}` as const;
  const versions = useQuery({
    queryKey: ['builder-history', row?.id, row?.etag],
    enabled: open && row !== null,
    queryFn: async ({ signal }) =>
      (await api.get<{ readonly data: readonly Version[] }>(`${path}/_history`, { signal })).data.data,
  });
  const revert = async (version: number) => {
    await api.post(
      `${path}/_revert`,
      { data: { type: 'metadata-reverts', attributes: { version } } },
      row?.etag === null || row?.etag === undefined ? {} : { ifMatch: row.etag },
    );
    await store.reload();
    store.setPanel(null);
  };
  return (
    <>
      <Dialog
        open={open && reverting === null}
        onOpenChange={(next) => store.setPanel(next ? 'history' : null)}
        title={t('core.builder.history')}
      >
        {versions.isPending ? <Skeleton /> : null}
        {versions.isError ? <ErrorMessage>{t('core.builder.historyError')}</ErrorMessage> : null}
        <ol className="grid gap-2">
          {versions.data?.map(({ id, attributes }, index) => (
            <li key={id} className="grid gap-1">
              <span className="text-sm">
                {t('core.builder.version', {
                  number: attributes.versionNumber,
                  change: attributes.changeType,
                  at: attributes.createdAt,
                })}
              </span>
              {index === 0 ? null : (
                <div className="flex gap-1">
                  <Button variant="secondary" size="sm" onClick={() => setComparing(attributes.versionNumber)}>
                    {t('core.builder.compare')}
                  </Button>
                  <Button variant="secondary" size="sm" onClick={() => setReverting(attributes.versionNumber)}>
                    {t('core.builder.revert')}
                  </Button>
                </div>
              )}
              {comparing === attributes.versionNumber ? <VersionDiff path={path} version={comparing} /> : null}
            </li>
          ))}
        </ol>
      </Dialog>
      <ConfirmDialog
        open={reverting !== null}
        onOpenChange={(next) => {
          if (!next) {
            setReverting(null);
          }
        }}
        title={t('core.builder.revertTitle')}
        description={t(dirty ? 'core.builder.revertDirty' : 'core.builder.revertClean')}
        confirmLabel={t('core.builder.revert')}
        onConfirm={async () => {
          if (reverting !== null) {
            await revert(reverting);
          }
        }}
      />
    </>
  );
}
