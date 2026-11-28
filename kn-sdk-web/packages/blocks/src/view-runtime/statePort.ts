/**
 * The view state a view input writes (kn-dev spec p6/06 C17). Inside a mounted view, an input
 * reads and writes the entry its `state` prop names, through the controller, so `setState`,
 * bindings and `invoke` inputs see the same value. Outside a view (a story, setup code), the input
 * keeps its value itself.
 */
import { createContext, useContext, useState, useSyncExternalStore } from 'react';
import type { ViewClock } from '../date-range/init.ts';
import type { ValueSchema } from './values.ts';

export interface ViewStatePort {
  subscribe(listener: () => void): () => void;
  version(): number;
  /** The entry's value; undefined for an undeclared one. */
  value(name: string): unknown;
  schema(name: string): ValueSchema | undefined;
  /** Validates and commits; `false` leaves the old value. */
  write(name: string, value: unknown): boolean;
  /** Several entries in one commit, all or none (kn-dev spec p2/43 R32). */
  writeAll(values: Readonly<Record<string, unknown>>): boolean;
  /** Every source bound to one of `names` reads again, even with no value changed (R32). */
  refresh(names: readonly string[]): void;
  /** The view's clock: now, the zone and the week start (R10, R30). */
  clock(): ViewClock;
}

export const ViewStateContext = createContext<ViewStatePort | null>(null);

export interface StateEntry {
  /** The string value, or null for an empty nullable entry (or no value yet outside a view). */
  readonly value: string | null;
  /** The entry's `maxLength`, when the view's schema has one. */
  readonly maxLength: number | undefined;
  /** Writes a string, or clears: `null` where the entry allows it, else the empty string. */
  write(next: string | null): void;
}

const noSubscribe = (): (() => void) => () => {};
const noVersion = (): number => 0;

/** The entry `name` of the view around this input, or a local value outside a view. */
export function useStateEntry(name: string): StateEntry {
  const port = useContext(ViewStateContext);
  const [local, setLocal] = useState<string | null>(null);
  useSyncExternalStore(port?.subscribe ?? noSubscribe, port?.version ?? noVersion, port?.version ?? noVersion);
  if (port === null) {
    return { value: local, maxLength: undefined, write: setLocal };
  }
  const current = port.value(name);
  return {
    value: typeof current === 'string' ? current : null,
    maxLength: port.schema(name)?.maxLength,
    write: (next) => {
      if (next !== null || !port.write(name, null)) {
        port.write(name, next ?? '');
      }
    },
  };
}
