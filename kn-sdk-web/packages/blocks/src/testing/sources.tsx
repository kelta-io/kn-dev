/**
 * Fixed view sources for stories and tests (kn-dev spec p4/16 G2): what a mounted view's
 * `ViewSourceContext` serves, from plain values.
 */
import { type ReactNode, useMemo } from 'react';
import type { Resolved, SourcePaging } from '../view-runtime/controller.ts';
import { ViewSourceContext, type ViewSourcePort } from '../view-runtime/sourcePort.ts';

export interface StaticSourcesProps {
  /** Each source's normalized result; `'pending'` or `'error'` for a read that has none. */
  readonly sources: Readonly<Record<string, unknown>>;
  readonly paging?: Readonly<Record<string, SourcePaging>> | undefined;
  readonly onLoadMore?: ((name: string) => void) | undefined;
  readonly onRetry?: ((name: string) => void) | undefined;
  readonly onReread?: (() => void) | undefined;
  readonly children: ReactNode;
}

const IDLE: SourcePaging = { more: false, loading: false, failed: false };

export function StaticSources({
  sources,
  paging = {},
  onLoadMore,
  onRetry,
  onReread,
  children,
}: StaticSourcesProps): ReactNode {
  const port = useMemo<ViewSourcePort>(
    () => ({
      subscribe: () => () => {},
      version: () => 0,
      status: (name): Resolved => {
        if (!Object.hasOwn(sources, name)) {
          return { kind: 'missing' };
        }
        const value = sources[name];
        return value === 'pending'
          ? { kind: 'pending' }
          : value === 'error'
            ? { kind: 'error' }
            : { kind: 'value', value };
      },
      error: () => null,
      paging: (name) => paging[name] ?? IDLE,
      loadMore: (name) => onLoadMore?.(name),
      retry: (name) => onRetry?.(name),
      reread: () => onReread?.(),
    }),
    [sources, paging, onLoadMore, onRetry, onReread],
  );
  return <ViewSourceContext.Provider value={port}>{children}</ViewSourceContext.Provider>;
}
