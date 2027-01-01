/**
 * `kn.report` (kn-dev spec p11/07 R1–R5): a workspace report on another page. The core finds it and its
 * values; the report itself is a session of its own (`NearReport`). Nothing is drawn for a reader who may
 * not open it, its heading included.
 */
import type { RenderModelReport } from '@kn/protocol';
import { ErrorMessage, Section, Skeleton } from '@kn/ui';
import { type ReactNode, useState } from 'react';
import type { ViewComponentProps } from '../view-runtime/registry.tsx';
import { NearReport } from './NearReport.tsx';

export function ReportNode({ model, dispatch }: ViewComponentProps<RenderModelReport>): ReactNode {
  const target = JSON.stringify(model?.target ?? null);
  const [gone, setGone] = useState<string | null>(null);
  if (model?.status === 'hidden') return null;
  if (model?.status === 'error') {
    return (
      <ErrorMessage
        testId="kn-report"
        title={model.errorText ?? ''}
        onRetry={() => dispatch('$retry')}
        retryLabel={model.retryLabel ?? ''}
      />
    );
  }
  if (model?.status !== 'ready' || model.target === undefined) {
    return <Skeleton testId="kn-report-embed-loading" className="h-32 w-full" />;
  }
  if (gone === target) return null;
  return (
    <Section testId="kn-report" title={model.title ?? ''}>
      <NearReport target={model.target} onGone={() => setGone(target)} />
    </Section>
  );
}
