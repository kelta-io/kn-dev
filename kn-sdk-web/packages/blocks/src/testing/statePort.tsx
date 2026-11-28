/** A view state port over a plain map, for the view inputs' tests and stories (kn-dev spec p6/06 C17). */
import type { ReactNode } from 'react';
import type { ViewClock } from '../date-range/init.ts';
import { ViewStateContext, type ViewStatePort } from '../view-runtime/statePort.ts';
import { type ValueSchema, valueProblem } from '../view-runtime/values.ts';

export interface FakeStatePort extends ViewStatePort {
  /** Every committed write, in order. */
  readonly writes: { readonly name: string; readonly value: unknown }[];
  values(): Readonly<Record<string, unknown>>;
}

/** The fake's clock unless a test gives one. */
export const FAKE_CLOCK: ViewClock = { now: '2026-03-31T12:00:00Z', timeZone: 'UTC', weekStart: 1 };

export function fakeStatePort(
  entries: Readonly<Record<string, { readonly schema: ValueSchema; readonly default: unknown }>>,
  clock: ViewClock = FAKE_CLOCK,
): FakeStatePort & { readonly refreshed: (readonly string[])[] } {
  let values: Record<string, unknown> = Object.fromEntries(
    Object.entries(entries).map(([name, entry]) => [name, entry.default]),
  );
  let revision = 0;
  const listeners = new Set<() => void>();
  const writes: { name: string; value: unknown }[] = [];
  const refreshed: (readonly string[])[] = [];
  const notify = (): void => {
    revision += 1;
    for (const listener of [...listeners]) {
      listener();
    }
  };
  return {
    writes,
    refreshed,
    clock: () => clock,
    refresh: (names) => {
      refreshed.push(names);
    },
    writeAll(next) {
      for (const [name, value] of Object.entries(next)) {
        const schema = entries[name]?.schema;
        if (schema === undefined || valueProblem(schema, value) !== null) {
          return false;
        }
      }
      values = { ...values, ...next };
      for (const [name, value] of Object.entries(next)) {
        writes.push({ name, value });
      }
      notify();
      return true;
    },
    values: () => values,
    subscribe(listener) {
      listeners.add(listener);
      return () => {
        listeners.delete(listener);
      };
    },
    version: () => revision,
    value: (name) => values[name],
    schema: (name) => entries[name]?.schema,
    write(name, value) {
      const schema = entries[name]?.schema;
      if (schema === undefined || valueProblem(schema, value) !== null) {
        return false;
      }
      values = { ...values, [name]: value };
      writes.push({ name, value });
      revision += 1;
      for (const listener of [...listeners]) {
        listener();
      }
      return true;
    },
  };
}

export function WithState({ port, children }: { readonly port: ViewStatePort; readonly children: ReactNode }) {
  return <ViewStateContext.Provider value={port}>{children}</ViewStateContext.Provider>;
}
