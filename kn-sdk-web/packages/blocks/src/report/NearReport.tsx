/** A report's place on another page (kn-dev spec p11/07 R4): opened once it comes near the screen. */
import { Skeleton } from '@kn/ui';
import type { OpenTarget } from '@kn/ui-core';
import { lazy, type ReactNode, Suspense, useEffect, useRef, useState } from 'react';

const LazyEmbedded = lazy(async () => ({ default: (await import('./EmbeddedReport.tsx')).EmbeddedReport }));

/** How far from the screen a report starts to load. */
const NEAR = '300px';

export function NearReport({
  target,
  generation = 0,
  onGone,
}: {
  /** The model's `target`, as the core gave it. */
  readonly target: object;
  /** Grows when the reader asks for figures of now. */
  readonly generation?: number;
  readonly onGone: () => void;
}): ReactNode {
  const place = useRef<HTMLDivElement>(null);
  const [near, setNear] = useState(false);
  useEffect(() => {
    if (near || place.current === null) return undefined;
    if (typeof IntersectionObserver === 'undefined') {
      setNear(true);
      return undefined;
    }
    const observer = new IntersectionObserver(
      (entries) => {
        if (entries.some(({ isIntersecting }) => isIntersecting)) setNear(true);
      },
      { rootMargin: NEAR },
    );
    observer.observe(place.current);
    return () => observer.disconnect();
  }, [near]);
  const loading = <Skeleton testId="kn-report-embed-loading" className="h-32 w-full" />;
  return (
    <div ref={place} className="min-w-0">
      {near ? (
        <Suspense fallback={loading}>
          <LazyEmbedded key={generation} target={target as OpenTarget} loading={loading} onGone={onGone} />
        </Suspense>
      ) : (
        loading
      )}
    </div>
  );
}
