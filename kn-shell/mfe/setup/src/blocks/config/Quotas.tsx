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
import { createContext, type ReactNode, useContext, useState } from 'react';
import { type QuotaState, quotaReading, sourceScope, tenantWritable } from './model.ts';
import { readSettings, removeOverride, type Setting, type StoredValue, saveOverride } from './settings.ts';

const TONES: Readonly<Record<QuotaState, 'neutral' | 'success' | 'warning' | 'danger'>> = {
  unlimited: 'neutral',
  unknown: 'neutral',
  within: 'success',
  at: 'warning',
  over: 'danger',
};

const columnNames = ['quota', 'used', 'limit', 'status', 'source', 'actions'] as const;
type Column = (typeof columnNames)[number];
interface Row {
  readonly setting: Setting;
  readonly override?: StoredValue | undefined;
  readonly editing: boolean;
  readonly limit: string;
  readonly failed: boolean;
  readonly edit: () => void;
  readonly cancel: () => void;
  readonly setLimit: (value: string) => void;
  readonly save: () => void;
  readonly reset: () => void;
}
const CurrentRow = createContext<Row | null>(null);

function RowAction({ operation }: { operation: string }) {
  const row = useContext(CurrentRow);
  const t = useT();
  if (!row || !tenantWritable(row.setting.attributes.definition)) return null;
  if (operation === 'reset')
    return row.override && !row.editing ? (
      <Button size="sm" variant="secondary" onClick={row.reset}>
        {t('core.quotas.reset')}
      </Button>
    ) : null;
  if (operation !== 'set') return null;
  return row.editing ? (
    <>
      <Button size="sm" onClick={row.save}>
        {t('core.quotas.save')}
      </Button>
      <Button size="sm" variant="secondary" onClick={row.cancel}>
        {t('core.quotas.cancel')}
      </Button>
    </>
  ) : (
    <Button size="sm" variant="secondary" onClick={row.edit}>
      {t('core.quotas.edit')}
    </Button>
  );
}
export function QuotaAction({ props }: ViewComponentProps) {
  return <RowAction operation={String(props.operation)} />;
}

function ColumnCell({
  field,
  label,
  testId,
  actions,
}: {
  field: Column;
  label: string;
  testId?: string;
  actions?: ReactNode;
}) {
  const row = useContext(CurrentRow);
  const t = useT();
  if (!row) return <TableHeaderCell testId={testId}>{label}</TableHeaderCell>;
  const { key, value, definition, source } = row.setting.attributes;
  const used = row.setting.meta?.usage?.used;
  switch (field) {
    case 'quota':
      return (
        <TableCell>
          <div className="font-medium">{definition?.label ?? key}</div>
          <div className="text-xs text-muted-fg">{key}</div>
        </TableCell>
      );
    case 'used':
      return (
        <TableCell data-testid="quota-used">
          {typeof used === 'number' ? used : t('core.quotas.unknownUsage')}
        </TableCell>
      );
    case 'limit':
      return (
        <TableCell data-testid="quota-limit">
          {row.editing ? (
            <Field
              id={`quota-${key}`}
              label={t('core.quotas.newLimit')}
              error={row.failed ? t('core.quotas.saveError') : null}
            >
              {(aria) => (
                <Input
                  {...aria}
                  inputMode="numeric"
                  value={row.limit}
                  placeholder={t('core.quotas.unlimited')}
                  onChange={(event) => row.setLimit(event.target.value)}
                />
              )}
            </Field>
          ) : value === null ? (
            t('core.quotas.unlimited')
          ) : (
            String(value)
          )}
        </TableCell>
      );
    case 'status': {
      const reading = quotaReading(value, used);
      const state = t(`core.quotas.state.${reading.state}`);
      return (
        <TableCell>
          <Badge tone={TONES[reading.state]} testId="quota-state">
            {reading.percent === null ? state : t('core.quotas.percent', { state, percent: reading.percent })}
          </Badge>
        </TableCell>
      );
    }
    case 'source':
      return (
        <TableCell>
          <Badge>{sourceScope(source)}</Badge>
        </TableCell>
      );
    case 'actions':
      return (
        <TableCell>
          <div className="flex gap-1">
            {actions ?? (
              <>
                <RowAction operation="set" />
                <RowAction operation="reset" />
              </>
            )}
          </div>
        </TableCell>
      );
  }
}

export function QuotaColumn({ props, testId, slots }: ViewComponentProps) {
  const t = useT();
  const field = props.field as Column;
  return (
    <ColumnCell
      field={field}
      actions={slots.actions}
      testId={testId}
      label={String(props.label || t(`core.quotas.${field}`))}
    />
  );
}

export function Quotas({ slots }: ViewComponentProps): ReactNode {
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
  const columns =
    slots.columns ??
    columnNames.map((field) => <ColumnCell key={field} field={field} label={t(`core.quotas.${field}`)} />);
  return (
    <Page testId="quotas">
      {slots.heading ?? <PageHeader title={t('core.quotas.title')} description={t('core.quotas.description')} />}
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
            <TableRow>{columns}</TableRow>
          </thead>
          <tbody>
            {rows.map((setting) => {
              const key = setting.attributes.key;
              const used = setting.meta?.usage?.used;
              const reading = quotaReading(setting.attributes.value, used);
              const override = read.data?.overrides.get(key);
              return (
                <TableRow key={key} data-testid="quota-row" data-key={key} data-state={reading.state}>
                  <CurrentRow.Provider
                    value={{
                      setting,
                      override,
                      editing: editing === key,
                      limit,
                      failed,
                      setLimit,
                      edit: () => {
                        setEditing(key);
                        setFailed(false);
                        setLimit(setting.attributes.value === null ? '' : String(setting.attributes.value));
                      },
                      cancel: () => setEditing(null),
                      save: () =>
                        void saveOverride(api, key, override, limit.trim() === '' ? null : Number(limit)).then(
                          refresh,
                          () => setFailed(true),
                        ),
                      reset: () => {
                        if (override) void removeOverride(api, override).then(refresh, () => setFailed(true));
                      },
                    }}
                  >
                    {columns}
                  </CurrentRow.Provider>
                </TableRow>
              );
            })}
          </tbody>
        </Table>
      )}
    </Page>
  );
}
