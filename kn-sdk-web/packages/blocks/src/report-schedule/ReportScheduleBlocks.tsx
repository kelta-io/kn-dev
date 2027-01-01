import { Skeleton } from '@kn/ui';
import { type ComponentType, lazy, type ReactNode, Suspense } from 'react';
import type { ViewComponentProps } from '../view-runtime/registry.tsx';

/** The schedule screens are chunks of their own: a page that only shows a report loads none (kn-dev spec p11/06). */
function loaded(load: () => Promise<{ default: ComponentType<ViewComponentProps> }>) {
  const Lazy = lazy(load);
  return (props: ViewComponentProps): ReactNode => (
    <Suspense fallback={<Skeleton className="h-96 w-full" testId={`${props.testId}-loading`} />}>
      <Lazy {...props} />
    </Suspense>
  );
}

export const ReportScheduleBlock = loaded(async () => ({
  default: (await import('./ScheduleForm.tsx')).ReportScheduleNode,
}));
export const ReportScheduleRunsBlock = loaded(async () => ({
  default: (await import('./Runs.tsx')).ReportScheduleRunsNode,
}));
export const ReportScheduleListBlock = loaded(async () => ({
  default: (await import('./Lists.tsx')).ReportScheduleListNode,
}));
