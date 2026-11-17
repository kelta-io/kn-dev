// `kn-observability.log-list` (kn-dev spec p5/17 C26): the tenant's visible log lines, newest
// first. Every value is text; a row's trace id links to its request by route name, built only
// from a validated id.
import { useApi } from '@kn/sdk/react';
import type { ModuleComponentProps } from '@kn/shell-api';
import { useNavigation } from '@kn/shell-api';
import { useT } from '@kn/ui';
import { Fragment, useEffect, useState } from 'react';
import { type LogRow, listLogs } from './api.ts';
import { Attributes, Problem, RangeControl } from './RangeControl.tsx';
import { REQUEST_ROUTE } from './RequestList.tsx';
import { rangeQuery, useUrlState } from './state.ts';
import { useList } from './useList.ts';

const KEYS = ['range', 'from', 'to', 'q', 'level', 'service', 'traceId'] as const;
const LEVELS = ['trace', 'debug', 'info', 'warn', 'error'] as const;
/** The text filter waits this long after the last key (C26). */
export const DEBOUNCE_MS = 400;

export function logFilters(state: Readonly<Record<(typeof KEYS)[number], string>>): Array<readonly [string, string]> {
  const out = rangeQuery(state.range, state.from, state.to);
  for (const key of ['q', 'level', 'service', 'traceId'] as const) {
    if (state[key] !== '') {
      out.push([`filter[${key}]`, state[key]]);
    }
  }
  return out;
}

export function LogList({ testId }: ModuleComponentProps) {
  const t = useT();
  const api = useApi();
  const navigation = useNavigation();
  const [state, update] = useUrlState(KEYS);
  const [typed, setTyped] = useState(state.q);
  const [cursor, setCursor] = useState<ReadonlyArray<readonly [string, string]> | undefined>(undefined);
  const [refreshed, setRefreshed] = useState(0);
  const [open, setOpen] = useState<string | undefined>(undefined);
  useEffect(() => {
    if (typed === state.q) {
      return undefined;
    }
    const timer = setTimeout(() => {
      setCursor(undefined);
      update({ q: typed });
    }, DEBOUNCE_MS);
    return () => clearTimeout(timer);
  }, [typed, state.q, update]);
  const list = useList<LogRow>(
    (query, signal) => listLogs(api, query, signal),
    () => cursor ?? logFilters(state),
    JSON.stringify([state, cursor, refreshed]),
  );
  const change = (changes: Partial<Record<(typeof KEYS)[number], string>>) => {
    setCursor(undefined);
    update(changes);
  };
  return (
    <section data-testid={testId}>
      <RangeControl range={state.range} from={state.from} to={state.to} onChange={change} />
      <fieldset>
        <label>
          {t('module.kn-observability.filter.q')}
          <input value={typed} maxLength={200} onChange={(event) => setTyped(event.target.value)} />
        </label>
        <label>
          {t('module.kn-observability.filter.level')}
          <select value={state.level} onChange={(event) => change({ level: event.target.value })}>
            <option value="">{t('module.kn-observability.filter.any')}</option>
            {LEVELS.map((level) => (
              <option key={level} value={level}>
                {level}
              </option>
            ))}
          </select>
        </label>
        <label>
          {t('module.kn-observability.filter.service')}
          <input
            value={state.service}
            maxLength={64}
            onChange={(event) => change({ service: event.target.value.trim() })}
          />
        </label>
      </fieldset>
      <button
        type="button"
        onClick={() => {
          setCursor(undefined);
          setRefreshed((n) => n + 1);
        }}
      >
        {t('module.kn-observability.refresh')}
      </button>
      <LogRows
        list={list}
        open={open}
        setOpen={setOpen}
        href={(trace) => navigation.href(REQUEST_ROUTE, { traceId: trace })}
      />
      {list.kind === 'ok' && list.value.next !== undefined && (
        <button type="button" onClick={() => setCursor(list.value.next)}>
          {t('module.kn-observability.next')}
        </button>
      )}
    </section>
  );
}

export interface LogRowsProps {
  readonly list: ReturnType<typeof useList<LogRow>>;
  readonly open: string | undefined;
  readonly setOpen: (id: string | undefined) => void;
  /** The request page of a validated trace id; undefined: no trace column link. */
  readonly href: ((trace: string) => string) | undefined;
}

/** The log table, shared with the request detail's Logs tab. */
export function LogRows({ list, open, setOpen, href }: LogRowsProps) {
  const t = useT();
  if (list.kind === 'loading') {
    return <p>{t('module.kn-observability.loading')}</p>;
  }
  if (list.kind !== 'ok') {
    return <Problem kind={list.kind} />;
  }
  if (list.value.rows.length === 0) {
    return <p data-testid="kn-observability-empty">{t('module.kn-observability.empty')}</p>;
  }
  return (
    <table>
      <thead>
        <tr>
          <th>{t('module.kn-observability.column.timestamp')}</th>
          <th>{t('module.kn-observability.column.level')}</th>
          <th>{t('module.kn-observability.column.service')}</th>
          <th>{t('module.kn-observability.column.message')}</th>
          {href !== undefined && <th>{t('module.kn-observability.column.trace')}</th>}
        </tr>
      </thead>
      <tbody>
        {list.value.rows.map((row) => (
          <Fragment key={row.id}>
            <tr
              data-testid="kn-observability-log-row"
              aria-expanded={open === row.id}
              tabIndex={0}
              onClick={() => setOpen(open === row.id ? undefined : row.id)}
              onKeyDown={(event) => {
                if (event.key === 'Enter') {
                  setOpen(open === row.id ? undefined : row.id);
                }
              }}
            >
              <td>{row.timestamp}</td>
              <td>
                <span data-level={row.level ?? ''}>{row.level ?? ''}</span>
              </td>
              <td>{row.service ?? ''}</td>
              <td>{row.message}</td>
              {href !== undefined && (
                <td>
                  {row.traceId !== undefined && (
                    <a
                      data-testid="kn-observability-trace-link"
                      href={href(row.traceId)}
                      onClick={(event) => event.stopPropagation()}
                    >
                      {row.traceId.slice(0, 16)}
                    </a>
                  )}
                </td>
              )}
            </tr>
            {open === row.id && (
              <tr>
                <td colSpan={href === undefined ? 4 : 5}>
                  <Attributes values={row.attributes} />
                </td>
              </tr>
            )}
          </Fragment>
        ))}
      </tbody>
    </table>
  );
}
