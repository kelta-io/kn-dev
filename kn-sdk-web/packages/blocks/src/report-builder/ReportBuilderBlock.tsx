import { Skeleton } from '@kn/ui';
import { lazy, type ReactNode, Suspense } from 'react';
import type { ViewComponentProps } from '../view-runtime/registry.tsx';

// The builder is a chunk of its own: a page that only shows a report never loads it (kn-dev spec p11/04 R36).
const LazyBuilder = lazy(async () => ({ default: (await import('./ReportBuilder.tsx')).ReportBuilderNode }));

export const ReportBuilderBlock = (props: ViewComponentProps): ReactNode => (
  <Suspense fallback={<Skeleton className="h-96 w-full" data-testid={`${props.testId}-builder-loading`} />}>
    <LazyBuilder {...props} />
  </Suspense>
);
