/** A view state port over a plain map, for the view inputs' tests and stories (kn-dev spec p6/06 C17). */
import type { ReactNode } from 'react';
import { ViewStateContext, type ViewStatePort } from '../view-runtime/statePort.ts';
import { type ValueSchema, valueProblem } from '../view-runtime/values.ts';

export interface FakeStatePort extends ViewStatePort {
  /** Every committed write, in order. */
  readonly writes: { readonly name: string; readonly value: unknown }[];
  values(): Readonly<Record<string, unknown>>;
}

export function fakeStatePort(
  entries: Readonly<Record<string, { readonly schema: ValueSchema; readonly default: unknown }>>,
): FakeStatePort {
  let values: Record<string, unknown> = Object.fromEntries(
    Object.entries(entries).map(([name, entry]) => [name, entry.default]),
  );
  let revision = 0;
  const listeners = new Set<() => void>();
  const writes: { name: string; value: unknown }[] = [];
  return {
    writes,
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
