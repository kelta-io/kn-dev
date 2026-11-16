// `kn.quotas` (spec p2/19 R10): each quota setting with its usage (`meta.usage`), effective limit
// and source. Unlimited, at the limit (zero included), over, within and unknown usage are distinct
// states: an unavailable count is never shown as zero, and no percentage is made up for an
// unlimited or unknown one. A limit is this tenant's override, like any setting.
import type { ViewComponentProps } from '@kn/blocks/view-runtime';
import { useApi } from '@kn/sdk/react';
import {
  Badge,
  Button,
  EmptyState,
  ErrorMessage,
  Field,
  Input,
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
import { type QuotaState, quotaReading, sourceScope, tenantWritable } from './model.ts';
import { readSettings, removeOverride, saveOverride } from './settings.ts';

const TONES: Readonly<Record<QuotaState, 'neutral' | 'success' | 'warning' | 'danger'>> = {
  unlimited: 'neutral',
  unknown: 'neutral',
  within: 'success',
  at: 'warning',
  over: 'danger',
};

export function Quotas(_: ViewComponentProps): ReactNode {
  const t = useT();
  const api = useApi();
  const client = useQueryClient();
  const [editing, setEditing] = useState<string | null>(null);
  const [limit, setLimit] = useState('');
  const [failed, setFailed] = useState(false);
  const read = useQuery({ queryKey: ['admin-settings'], queryFn: ({ signal }) => readSettings(api, signal) });
  const refresh = async () => {
    setEditing(null);
    setFailed(false);
    await client.invalidateQueries({ queryKey: ['admin-settings'] });
  };
  const rows = read.data?.settings.filter((setting) => setting.attributes.definition?.quota !== undefined) ?? [];
  return (
    <Page testId="quotas">
      <PageHeader title={t('core.quotas.title')} description={t('core.quotas.description')} />
      {read.isPending ? <Skeleton /> : null}
      {read.isError ? (
        <ErrorMessage title={t('core.quotas.error')} onRetry={() => void read.refetch()} testId="error-message" />
      ) : null}
      {read.data !== undefined && rows.length === 0 ? (
        <EmptyState title={t('core.quotas.empty')} testId="empty-state" />
      ) : null}
      {rows.length === 0 ? null : (
        <Table>
          <thead>
            <TableRow>
              <TableHeaderCell>{t('core.quotas.quota')}</TableHeaderCell>
              <TableHeaderCell>{t('core.quotas.used')}</TableHeaderCell>
              <TableHeaderCell>{t('core.quotas.limit')}</TableHeaderCell>
              <TableHeaderCell>{t('core.quotas.status')}</TableHeaderCell>
              <TableHeaderCell>{t('core.quotas.source')}</TableHeaderCell>
              <TableHeaderCell>{t('core.quotas.actions')}</TableHeaderCell>
            </TableRow>
          </thead>
          <tbody>
            {rows.map((setting) => {
              const key = setting.attributes.key;
              const used = setting.meta?.usage?.used;
              const reading = quotaReading(setting.attributes.value, used);
              const override = read.data?.overrides.get(key);
              return (
                <TableRow key={key} data-testid="quota-row" data-key={key} data-state={reading.state}>
                  <TableCell>
                    <div className="font-medium">{setting.attributes.definition?.label ?? key}</div>
                    <div className="text-xs text-muted-fg">{key}</div>
                  </TableCell>
                  <TableCell data-testid="quota-used">
                    {typeof used === 'number' ? used : t('core.quotas.unknownUsage')}
                  </TableCell>
                  <TableCell data-testid="quota-limit">
                    {editing === key ? (
                      <Field
                        id={`quota-${key}`}
                        label={t('core.quotas.newLimit')}
                        error={failed ? t('core.quotas.saveError') : null}
                      >
                        {(aria) => (
                          <Input
                            {...aria}
                            inputMode="numeric"
                            value={limit}
                            placeholder={t('core.quotas.unlimited')}
                            onChange={(event) => setLimit(event.target.value)}
                          />
                        )}
                      </Field>
                    ) : setting.attributes.value === null ? (
                      t('core.quotas.unlimited')
                    ) : (
                      String(setting.attributes.value)
                    )}
                  </TableCell>
                  <TableCell>
                    <Badge tone={TONES[reading.state]} testId="quota-state">
                      {reading.percent === null
                        ? t(`core.quotas.state.${reading.state}`)
                        : t('core.quotas.percent', {
                            state: t(`core.quotas.state.${reading.state}`),
                            percent: reading.percent,
                          })}
                    </Badge>
                  </TableCell>
                  <TableCell>
                    <Badge>{sourceScope(setting.attributes.source)}</Badge>
                  </TableCell>
                  <TableCell>
                    {!tenantWritable(setting.attributes.definition) ? null : editing === key ? (
                      <div className="flex gap-1">
                        <Button
                          size="sm"
                          onClick={() =>
                            void saveOverride(api, key, override, limit.trim() === '' ? null : Number(limit)).then(
                              refresh,
                              () => setFailed(true),
                            )
                          }
                        >
                          {t('core.quotas.save')}
                        </Button>
                        <Button size="sm" variant="secondary" onClick={() => setEditing(null)}>
                          {t('core.quotas.cancel')}
                        </Button>
                      </div>
                    ) : (
                      <div className="flex gap-1">
                        <Button
                          size="sm"
                          variant="secondary"
                          onClick={() => {
                            setEditing(key);
                            setFailed(false);
                            setLimit(setting.attributes.value === null ? '' : String(setting.attributes.value));
                          }}
                        >
                          {t('core.quotas.edit')}
                        </Button>
                        {override === undefined ? null : (
                          <Button
                            size="sm"
                            variant="secondary"
                            onClick={() => void removeOverride(api, override).then(refresh)}
                          >
                            {t('core.quotas.reset')}
                          </Button>
                        )}
                      </div>
                    )}
                  </TableCell>
                </TableRow>
              );
            })}
          </tbody>
        </Table>
      )}
    </Page>
  );
}
