/**
 * `FieldBinder` as `@kn/blocks` exports it (kn-dev spec p8/40 R38): a lazy chunk. Its search box,
 * tree and value editor are chunks of their own, loaded when a chip first opens.
 */
import { Skeleton } from '@kn/ui';
import { lazy, type ReactNode, Suspense } from 'react';
import type { FieldBinderProps } from './FieldBinder.tsx';

const Binder = lazy(async () => ({ default: (await import('./FieldBinder.tsx')).FieldBinder }));

export function FieldBinder(props: FieldBinderProps): ReactNode {
  return (
    <Suspense fallback={<Skeleton className="h-9 w-full" />}>
      <Binder {...props} />
    </Suspense>
  );
}
