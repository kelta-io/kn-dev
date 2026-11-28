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
  const port: ViewSourcePort = useMemo<ViewSourcePort>(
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
      // A `$source` binding with a path, read from the fixed results; anything else is itself.
      resolve: (value): Resolved => {
        if (typeof value !== 'object' || value === null || !('$source' in value)) {
          return { kind: 'value', value };
        }
        const binding = value as { $source: string; path?: readonly (string | number)[] };
        const status = port.status(binding.$source);
        if (status.kind !== 'value') {
          return status;
        }
        let current: unknown = status.value;
        for (const segment of binding.path ?? []) {
          current =
            typeof current === 'object' && current !== null ? (current as Record<string, unknown>)[segment] : undefined;
        }
        return current === undefined ? { kind: 'missing' } : { kind: 'value', value: current };
      },
    }),
    [sources, paging, onLoadMore, onRetry, onReread],
  );
  return <ViewSourceContext.Provider value={port}>{children}</ViewSourceContext.Provider>;
}
