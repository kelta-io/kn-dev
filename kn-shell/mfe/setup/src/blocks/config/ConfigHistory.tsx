// A config item's history (spec p2/19 R6): versions newest first with actor, time and operation,
// the difference from the current version, and revert as a new version under `If-Match`. Reading
// it needs VIEW_SETUP and the type's READ (annex §5, option A): a refusal shows as an error.
import { ConfirmDialog } from '@kn/blocks';
import { useApi } from '@kn/sdk/react';
import { Button, ErrorMessage, Section, Skeleton, Table, TableCell, TableHeaderCell, TableRow, useT } from '@kn/ui';
import { useQuery, useQueryClient } from '@tanstack/react-query';
import { type ReactNode, useState } from 'react';

interface Version {
  readonly id: string;
  readonly attributes: {
    readonly versionNumber: number;
    readonly changeType: string;
    readonly changeSource?: string;
    readonly changedBy?: string | null;
    readonly changedFields: readonly string[];
    readonly createdAt: string;
  };
}

interface Change {
  readonly field: string;
  readonly from?: unknown;
  readonly to?: unknown;
}

/** The longest value a difference shows: a form template's `source` is megabytes of base64. */
const SHOWN_MAX = 2000;

const shown = (value: unknown): string => {
  const text = value === undefined ? '' : JSON.stringify(value);
  return text.length > SHOWN_MAX ? `${text.slice(0, SHOWN_MAX)}…` : text;
};

function VersionDiff({ path, version }: { readonly path: string; readonly version: number }): ReactNode {
  const t = useT();
  const api = useApi();
  const diff = useQuery({
    queryKey: ['config-diff', path, version],
    queryFn: async ({ signal }) =>
      (
        await api.get<{ readonly data: { readonly attributes: { readonly changes: readonly Change[] } } }>(
          `${path}/_diff` as `/api/${string}`,
          { signal, query: { fromVersion: String(version), toVersion: 'current' } },
        )
      ).data.data.attributes.changes,
  });
  if (diff.isPending) {
    return <Skeleton />;
  }
  if (diff.isError) {
    return <ErrorMessage title={t('core.config.historyError')} testId="error-message" />;
  }
  if (diff.data.length === 0) {
    return <p className="text-xs">{t('core.config.noChange')}</p>;
  }
  return (
    <ul className="grid gap-1 text-xs" data-testid="config-diff">
      {diff.data.map((change) => (
        <li key={change.field}>
          {t('core.config.change', { field: change.field, from: shown(change.from), to: shown(change.to) })}
        </li>
      ))}
    </ul>
  );
}

export interface ConfigHistoryProps {
  readonly configType: string;
  readonly id: string;
  readonly readOnly: boolean;
  /** Called after a revert, once the queries are invalidated (the flow designer reloads its draft). */
  readonly onReverted?: (() => void) | undefined;
}

export function ConfigHistory({ configType, id, readOnly, onReverted }: ConfigHistoryProps): ReactNode {
  const t = useT();
  const api = useApi();
  const client = useQueryClient();
  const [comparing, setComparing] = useState<number | null>(null);
  const [reverting, setReverting] = useState<number | null>(null);
  const path = `/api/${encodeURIComponent(configType)}/${encodeURIComponent(id)}`;
  const versions = useQuery({
    queryKey: ['config-history', configType, id],
    queryFn: async ({ signal }) =>
      (await api.get<{ readonly data: readonly Version[] }>(`${path}/_history` as `/api/${string}`, { signal })).data
        .data,
  });
  const revert = async (version: number) => {
    const current = await api.get(path as `/api/${string}`);
    await api.post(
      `${path}/_revert` as `/api/${string}`,
      { data: { type: 'metadata-reverts', attributes: { version } } },
      current.etag === null ? {} : { ifMatch: current.etag },
    );
    await client.invalidateQueries();
    onReverted?.();
  };
  return (
    <Section title={t('core.config.history')}>
      <div data-testid="config-history">
        {versions.isPending ? <Skeleton /> : null}
        {versions.isError ? (
          <ErrorMessage
            title={t('core.config.historyError')}
            onRetry={() => void versions.refetch()}
            testId="error-message"
          />
        ) : null}
        {versions.data === undefined ? null : (
          <Table>
            <thead>
              <TableRow>
                <TableHeaderCell>{t('core.config.version')}</TableHeaderCell>
                <TableHeaderCell>{t('core.config.operation')}</TableHeaderCell>
                <TableHeaderCell>{t('core.config.actor')}</TableHeaderCell>
                <TableHeaderCell>{t('core.config.changedAt')}</TableHeaderCell>
                <TableHeaderCell>{t('core.config.fields')}</TableHeaderCell>
                <TableHeaderCell>{t('core.config.actions')}</TableHeaderCell>
              </TableRow>
            </thead>
            <tbody>
              {versions.data.map(({ id: versionId, attributes }, index) => (
                <TableRow key={versionId} data-testid="config-version" data-version={attributes.versionNumber}>
                  <TableCell>{attributes.versionNumber}</TableCell>
                  <TableCell>{attributes.changeType}</TableCell>
                  <TableCell>{attributes.changedBy ?? attributes.changeSource ?? ''}</TableCell>
                  <TableCell>{attributes.createdAt}</TableCell>
                  <TableCell>
                    {attributes.changedFields.join(', ')}
                    {comparing === attributes.versionNumber ? (
                      <VersionDiff path={path} version={attributes.versionNumber} />
                    ) : null}
                  </TableCell>
                  <TableCell>
                    {index === 0 ? null : (
                      <div className="flex gap-1">
                        <Button variant="secondary" size="sm" onClick={() => setComparing(attributes.versionNumber)}>
                          {t('core.config.compare')}
                        </Button>
                        {readOnly ? null : (
                          <Button variant="secondary" size="sm" onClick={() => setReverting(attributes.versionNumber)}>
                            {t('core.config.revert')}
                          </Button>
                        )}
                      </div>
                    )}
                  </TableCell>
                </TableRow>
              ))}
            </tbody>
          </Table>
        )}
      </div>
      <ConfirmDialog
        open={reverting !== null}
        onOpenChange={(next) => {
          if (!next) {
            setReverting(null);
          }
        }}
        title={t('core.config.revertTitle')}
        description={t('core.config.revertBody', { version: reverting ?? 0 })}
        confirmLabel={t('core.config.revert')}
        onConfirm={async () => {
          if (reverting !== null) {
            await revert(reverting);
          }
        }}
      />
    </Section>
  );
}
