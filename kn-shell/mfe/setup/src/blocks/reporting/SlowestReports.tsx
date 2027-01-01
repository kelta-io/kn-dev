// "Slowest this week" on the Reporting page (kn-dev spec p11/07 R24, R26): `GET
// /api/admin/report-usage`, slowest first as the server sorts it.
import { formatDuration } from '@kn/blocks';
import { recordKeys, useApi } from '@kn/sdk/react';
import {
  EmptyState,
  Field,
  NativeSelect,
  Section,
  Skeleton,
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeaderCell,
  TableRow,
  useLocale,
  useT,
} from '@kn/ui';
import { useQuery } from '@tanstack/react-query';
import { type ReactNode, useState } from 'react';
import { REPORT_USAGE_PATH } from '../../api.ts';
import { ReadFailure } from './ReadFailure.tsx';

/** The periods the server answers for, in days. */
const WEEK = 7;
const MONTH = 30;
const ROWS = 10;

interface ReportUsage {
  readonly id: string;
  readonly attributes: {
    readonly name: string;
    readonly displayName: string | null;
    /** Null for a report of the workspace. */
    readonly ownerName: string | null;
    readonly runs: number;
    /** Null for fewer than three: one reader would be named by the count. */
    readonly people: number | null;
    readonly failures: number;
    readonly medianMs: number | null;
    readonly longestMs: number | null;
    readonly databaseMs: number | null;
    readonly rowsRead: number | null;
  };
}

export function SlowestReports({ allowed }: { readonly allowed: boolean }): ReactNode {
  const t = useT();
  const locale = useLocale();
  const api = useApi();
  const [days, setDays] = useState(WEEK);
  const usage = useQuery({
    queryKey: [...recordKeys.all(api.slug), 'report-usage', days],
    enabled: allowed,
    queryFn: async ({ signal }) => {
      const answer = await api.get<{ readonly data: readonly ReportUsage[] }>(REPORT_USAGE_PATH, {
        signal,
        query: { 'filter[days]': String(days), 'page[size]': String(ROWS) },
      });
      return answer.data.data;
    },
  });
  const denied = t('core.reporting.usage.denied');
  const title = days === WEEK ? t('core.reporting.usage.week') : t('core.reporting.usage.month');
  const number = (value: number | null): string =>
    value === null ? t('core.reporting.usage.unknown') : new Intl.NumberFormat(locale).format(value);
  const time = (ms: number | null): string =>
    ms === null ? t('core.reporting.usage.unknown') : formatDuration(ms, locale);

  if (!allowed) {
    return (
      <Section title={title} testId="reporting-usage">
        <p className="text-muted-fg text-sm">{denied}</p>
      </Section>
    );
  }
  return (
    <Section title={title} testId="reporting-usage">
      <Field id="reporting-usage-days" label={t('core.reporting.usage.period')} className="max-w-48">
        {(aria) => (
          <NativeSelect {...aria} value={String(days)} onChange={(event) => setDays(Number(event.target.value))}>
            <option value={String(WEEK)}>{t('core.reporting.usage.days', { count: WEEK })}</option>
            <option value={String(MONTH)}>{t('core.reporting.usage.days', { count: MONTH })}</option>
          </NativeSelect>
        )}
      </Field>
      {usage.isPending ? (
        <Skeleton className="h-32 w-full" />
      ) : usage.isError ? (
        <ReadFailure error={usage.error} denied={denied} onRetry={() => void usage.refetch()} />
      ) : usage.data.length === 0 ? (
        <EmptyState title={t('core.reporting.usage.empty')} testId="reporting-usage-empty" />
      ) : (
        <Table aria-label={title} testId="reporting-usage-table">
          <TableHead>
            <TableRow>
              <TableHeaderCell>{t('core.reporting.usage.report')}</TableHeaderCell>
              <TableHeaderCell>{t('core.reporting.usage.owner')}</TableHeaderCell>
              <TableHeaderCell data-numeric>{t('core.reporting.usage.median')}</TableHeaderCell>
              <TableHeaderCell data-numeric>{t('core.reporting.usage.longest')}</TableHeaderCell>
              <TableHeaderCell data-numeric>{t('core.reporting.usage.database')}</TableHeaderCell>
              <TableHeaderCell data-numeric>{t('core.reporting.usage.rowsRead')}</TableHeaderCell>
              <TableHeaderCell data-numeric>{t('core.reporting.usage.runs')}</TableHeaderCell>
              <TableHeaderCell data-numeric>{t('core.reporting.usage.people')}</TableHeaderCell>
              <TableHeaderCell data-numeric>{t('core.reporting.usage.failures')}</TableHeaderCell>
            </TableRow>
          </TableHead>
          <TableBody>
            {usage.data.map(({ id, attributes: a }) => (
              <TableRow key={id}>
                <TableHeaderCell scope="row" className="text-fg text-sm">
                  {a.displayName ?? a.name}
                </TableHeaderCell>
                <TableCell>{a.ownerName ?? t('core.reporting.usage.workspace')}</TableCell>
                <TableCell data-numeric>{time(a.medianMs)}</TableCell>
                <TableCell data-numeric>{time(a.longestMs)}</TableCell>
                <TableCell data-numeric>{time(a.databaseMs)}</TableCell>
                <TableCell data-numeric>{number(a.rowsRead)}</TableCell>
                <TableCell data-numeric>{number(a.runs)}</TableCell>
                <TableCell data-numeric>
                  {a.people === null ? t('core.reporting.usage.few') : number(a.people)}
                </TableCell>
                <TableCell data-numeric>{number(a.failures)}</TableCell>
              </TableRow>
            ))}
          </TableBody>
        </Table>
      )}
      <p className="text-muted-fg text-xs">{t('core.reporting.usage.counts')}</p>
    </Section>
  );
}
