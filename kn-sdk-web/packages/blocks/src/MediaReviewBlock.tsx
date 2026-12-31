import { Skeleton } from '@kn/ui';
import { lazy, Suspense } from 'react';
import { useBlocks } from './context.tsx';

// The administrator's image review page stays outside the end-user graph (P6/15).
const LazyMediaReview = lazy(async () => ({ default: (await import('./MediaReview.tsx')).MediaReview }));

export function MediaReview() {
  const { permissions, fallbacks } = useBlocks();
  const held = permissions.systemPermissions;
  if (held.CUSTOMIZE_APPLICATION !== true || held.KN_FILES__USE !== true || held.API_ACCESS !== true) {
    return <fallbacks.Forbidden />;
  }
  return (
    <Suspense fallback={<Skeleton className="h-72 w-full" data-testid="kn-media-review-loading" />}>
      <LazyMediaReview />
    </Suspense>
  );
}
