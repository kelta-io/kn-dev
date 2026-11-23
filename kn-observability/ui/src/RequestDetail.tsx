// `kn-observability.request-detail` (kn-dev spec p5/17 C26): one request's header facts and two
// tabs, the span waterfall and the trace's log lines. Every value is text.
import { useApi } from '@kn/sdk/react';
import type { ModuleComponentProps } from '@kn/shell-api';
import { useT } from '@kn/ui';
import { useEffect, useState } from 'react';
import { type Answer, getTrace, type LogRow, listLogs, type SpanRow, type TraceDetail, traceId } from './api.ts';
import { LogRows } from './LogList.tsx';
import { Attributes, Problem } from './RangeControl.tsx';
import { useList } from './useList.ts';

/** A log query covers the trace's start to its end, widened by a minute each side. */
const LOG_MARGIN_MS = 60_000;

/** Each span with its depth below the listed spans (a parent not listed makes it a root). */
export function waterfall(spans: readonly SpanRow[]): Array<{ span: SpanRow; depth: number }> {
  const byId = new Map(spans.map((span) => [span.spanId, span]));
  const depth = (span: SpanRow, seen: Set<string>): number => {
    const parent = span.parentSpanId === null ? undefined : byId.get(span.parentSpanId);
    if (parent === undefined || seen.has(parent.spanId)) {
      return 0;
    }
    seen.add(parent.spanId);
    return depth(parent, seen) + 1;
  };
  return [...spans]
    .sort((a, b) => Date.parse(a.startedAt) - Date.parse(b.startedAt))
    .map((span) => ({ span, depth: depth(span, new Set([span.spanId])) }));
}

export function RequestDetail({ testId, props }: ModuleComponentProps) {
  const t = useT();
  const api = useApi();
  const trace = traceId(props.traceId);
  const [answer, setAnswer] = useState<Answer<TraceDetail> | { kind: 'loading' }>({ kind: 'loading' });
  const [tab, setTab] = useState<'spans' | 'logs'>('spans');
  const [open, setOpen] = useState<string | undefined>(undefined);
  useEffect(() => {
    if (trace === undefined) {
      setAnswer({ kind: 'not-found' });
      return undefined;
    }
    const controller = new AbortController();
    setAnswer({ kind: 'loading' });
    getTrace(api, trace, controller.signal).then(
      (value) => {
        if (!controller.signal.aborted) {
          setAnswer(value);
        }
      },
      () => {
        if (!controller.signal.aborted) {
          setAnswer({ kind: 'unavailable' });
        }
      },
    );
    return () => controller.abort();
  }, [api, trace]);
  if (answer.kind === 'loading') {
    return <p data-testid={testId}>{t('module.kn-observability.loading')}</p>;
  }
  if (answer.kind === 'failed' && answer.code === 'TELEMETRY_ANSWER_TOO_LARGE') {
    // C26 (Craig, 2026-11-23): the trace store refused the trace as too large; it exists.
    return (
      <section data-testid={testId}>
        <p data-testid="kn-observability-too-large">{t('module.kn-observability.detail.too-large')}</p>
      </section>
    );
  }
  if (answer.kind !== 'ok') {
    return (
      <section data-testid={testId}>
        <Problem kind={answer.kind} />
      </section>
    );
  }
  const detail = answer.value;
  const entry = detail.entries[0];
  const rows = waterfall(detail.spans);
  const starts = rows.map((row) => Date.parse(row.span.startedAt)).filter(Number.isFinite);
  const first = starts.length === 0 ? 0 : Math.min(...starts);
  const last = rows.reduce(
    (end, row) => Math.max(end, (Date.parse(row.span.startedAt) || first) + row.span.durationMs),
    first,
  );
  const total = Math.max(last - first, 1);
  return (
    <section data-testid={testId}>
      {entry !== undefined && (
        <dl>
          <dt>{t('module.kn-observability.column.method')}</dt>
          <dd>{entry.method}</dd>
          <dt>{t('module.kn-observability.detail.route')}</dt>
          <dd>{entry.route}</dd>
          <dt>{t('module.kn-observability.column.path')}</dt>
          <dd>{entry.path}</dd>
          <dt>{t('module.kn-observability.column.status')}</dt>
          <dd>{entry.status === null ? '' : String(entry.status)}</dd>
          <dt>{t('module.kn-observability.column.duration')}</dt>
          <dd>{`${entry.durationMs.toFixed(1)} ms`}</dd>
          <dt>{t('module.kn-observability.detail.started')}</dt>
          <dd>{entry.startedAt}</dd>
          <dt>{t('module.kn-observability.detail.user')}</dt>
          <dd>{entry.user ?? ''}</dd>
          <dt>{t('module.kn-observability.detail.request-id')}</dt>
          <dd>{entry.requestId ?? ''}</dd>
        </dl>
      )}
      <div role="tablist">
        <button type="button" role="tab" aria-selected={tab === 'spans'} onClick={() => setTab('spans')}>
          {t('module.kn-observability.tab.spans')}
        </button>
        <button type="button" role="tab" aria-selected={tab === 'logs'} onClick={() => setTab('logs')}>
          {t('module.kn-observability.tab.logs')}
        </button>
      </div>
      {tab === 'spans' && (
        <ol role="tabpanel">
          {rows.map(({ span, depth }) => {
            const start = Date.parse(span.startedAt);
            const offset = Number.isFinite(start) ? ((start - first) / total) * 100 : 0;
            const width = Math.max((span.durationMs / total) * 100, 0.5);
            return (
              <li
                key={span.spanId}
                data-testid="kn-observability-span-row"
                data-depth={depth}
                style={{ paddingInlineStart: `${depth}rem` }}
              >
                <button
                  type="button"
                  aria-expanded={open === span.spanId}
                  onClick={() => setOpen(open === span.spanId ? undefined : span.spanId)}
                >
                  <span>{span.service}</span> <span>{span.name}</span> <span>{`${span.durationMs.toFixed(1)} ms`}</span>
                </button>
                <div aria-hidden="true" style={{ position: 'relative', height: '0.5rem' }}>
                  <div
                    data-status={span.status}
                    style={{
                      position: 'absolute',
                      insetInlineStart: `${Math.min(offset, 100)}%`,
                      width: `${Math.min(width, 100)}%`,
                      height: '100%',
                      background: 'currentColor',
                    }}
                  />
                </div>
                {open === span.spanId && <Attributes values={span.attributes} />}
              </li>
            );
          })}
        </ol>
      )}
      {tab === 'logs' && <TraceLogs trace={detail.traceId} first={first} last={last} />}
    </section>
  );
}

function TraceLogs({ trace, first, last }: { readonly trace: string; readonly first: number; readonly last: number }) {
  const api = useApi();
  const [open, setOpen] = useState<string | undefined>(undefined);
  const list = useList<LogRow>(
    (query, signal) => listLogs(api, query, signal),
    () => [
      ['filter[traceId]', trace],
      ['filter[from]', new Date(first - LOG_MARGIN_MS).toISOString()],
      ['filter[to]', new Date(last + LOG_MARGIN_MS).toISOString()],
    ],
    trace,
  );
  return (
    <div role="tabpanel">
      <LogRows list={list} open={open} setOpen={setOpen} href={undefined} />
    </div>
  );
}
