/**
 * The core's own models of a report, from kn-protocol's render fixtures (kn-dev spec p11/02): the
 * patches of a fixture's first steps on the real `TreeStore`. A test or a story of a report block
 * draws what the core sends, never a model written by hand.
 */
import { type NodeRecord, TreeStore } from '@kn/ui-core';
import { blocksMessages } from '../messages.ts';

type Patch = Parameters<TreeStore['apply']>[0];

interface Fixture {
  readonly steps: ReadonlyArray<{ readonly expect: { readonly patches?: unknown } }>;
}

/** The tree after `steps` steps of `fixture`; every step when left out. */
export function fixtureTree(fixture: unknown, steps?: number): TreeStore {
  let store: TreeStore | undefined;
  for (const step of (fixture as Fixture).steps.slice(0, steps)) {
    for (const patch of (step.expect.patches ?? []) as Patch[]) {
      store ??= new TreeStore(patch.session);
      store.apply(patch);
    }
  }
  if (store === undefined) throw new Error('the fixture has no patch');
  return store;
}

/** The node `id` of the tree after `steps` steps. */
export function fixtureNode(fixture: unknown, id: string, steps?: number): NodeRecord {
  const node = fixtureTree(fixture, steps).node(id);
  if (node === undefined) throw new Error(`the fixture has no node ${id}`);
  return node;
}

const SAMPLE: Readonly<Record<string, string>> = {
  count: '2',
  from: '1 Jan',
  name: 'Sales by region',
  time: '09:30',
  to: '31 Mar',
  value: '12',
};

/** A fixture's text as a reader sees it: its message in English, its figure as a number. */
function readableText(text: string): string {
  const message = blocksMessages[text as keyof typeof blocksMessages] as string | { other: string } | undefined;
  if (message !== undefined) {
    return (typeof message === 'string' ? message : message.other).replace(
      /\{(\w+)\}/g,
      (whole, name: string) => SAMPLE[name] ?? whole,
    );
  }
  return text
    .replace(/⟦percent:([^|⟧]*)[^⟧]*⟧/g, (_, ratio: string) => `${(Number(ratio) * 100).toFixed(1)}%`)
    .replace(/⟦\w+:([^|⟧]*)[^⟧]*⟧/g, '$1');
}

/** `value` with every text of the fixture locale made readable: what a story draws. */
export function readable<T>(value: T): T {
  if (typeof value === 'string') return readableText(value) as T;
  if (Array.isArray(value)) return value.map(readable) as T;
  if (value === null || typeof value !== 'object') return value;
  return Object.fromEntries(Object.entries(value).map(([key, member]) => [key, readable(member)])) as T;
}
