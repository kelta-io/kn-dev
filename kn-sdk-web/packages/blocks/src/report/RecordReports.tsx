/**
 * `kn.record-reports` (kn-dev spec p11/07 R6–R8): the Reports tab of a record. The core chooses the report
 * and narrows it to the record; the others are links with the record in their address. Ask sends the
 * collection, never the record.
 */
import type { RenderModelRecordReports } from '@kn/protocol';
import { Section } from '@kn/ui';
import { type ReactNode, useEffect, useId, useRef, useState } from 'react';
import { RouteLink } from '../context.tsx';
import type { ViewComponentProps } from '../view-runtime/registry.tsx';
import { NearReport } from './NearReport.tsx';
import { AskForm } from './ReportAsk.tsx';

export function RecordReportsNode({ model, dispatch }: ViewComponentProps<RenderModelRecordReports>): ReactNode {
  const more = useId();
  const ready = model?.status === 'ready';
  const target = JSON.stringify(model?.target ?? null);
  const [gone, setGone] = useState<string | null>(null);
  // A tab draws its panel when it is opened: only then is it worth asking whether Ask is on.
  const opened = useRef(false);
  useEffect(() => {
    if (!ready || opened.current) return;
    opened.current = true;
    dispatch('open');
  }, [ready, dispatch]);
  if (model === undefined || !ready) return null;
  const others = model.more ?? [];
  return (
    <div data-testid="kn-record-reports" className="flex min-w-0 flex-col gap-6">
      {model.target === undefined || gone === target ? null : (
        <Section title={model.title ?? ''}>
          <NearReport target={model.target} onGone={() => setGone(target)} />
        </Section>
      )}
      {others.length === 0 ? null : (
        <div data-testid="kn-record-reports-more" className="flex flex-col gap-2">
          <h3 id={more} className="m-0 font-semibold text-sm">
            {model.moreTitle}
          </h3>
          <ul aria-labelledby={more} className="m-0 flex list-none flex-col gap-1 p-0">
            {others.map((report) => (
              <li key={report.key} className="flex flex-wrap items-baseline gap-x-2 text-sm">
                {report.link === null ? (
                  <span>{report.label}</span>
                ) : (
                  <RouteLink
                    testId="kn-record-reports-link"
                    className="text-primary underline-offset-2 hover:underline"
                    route={report.link.route}
                    params={report.link.params}
                    query={report.link.query}
                  >
                    {report.label}
                  </RouteLink>
                )}
                {report.owner === null ? null : <span className="text-muted-fg text-xs">{report.owner}</span>}
              </li>
            ))}
          </ul>
        </div>
      )}
      {(model.ask ?? null) === null ? null : (
        <AskForm ask={model.ask as NonNullable<typeof model.ask>} dispatch={dispatch} />
      )}
    </div>
  );
}
