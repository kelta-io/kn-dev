/**
 * The web's render tree store (kn-dev spec p2/46 R31–R34): one session's tree, kept flat by node
 * id, with each patch applied in order. A node's record holds its slots as child ids, so a value
 * op replaces one record and a structural op the parent's; each subscriber hears only its node.
 * Records are immutable: a changed node is a new object, so React's `useSyncExternalStore` sees
 * exactly what moved.
 */
import type { RenderPatch, RenderTree } from './types.ts';

type Json = null | boolean | number | string | Json[] | { [key: string]: Json };
type JsonObject = { [key: string]: Json };

/** One node as the store keeps it: every member of the tree's node, its slots as ids. */
export interface NodeRecord {
  readonly id: string;
  readonly kind: 'root' | 'component' | 'text';
  readonly key?: string;
  readonly version?: string;
  readonly status: 'ready' | 'pending' | 'error' | 'unsupported';
  readonly error?: { readonly code: string; readonly retryable: boolean };
  readonly props?: Readonly<Record<string, unknown>>;
  readonly model?: Readonly<Record<string, unknown>>;
  readonly slots: Readonly<Record<string, readonly string[]>>;
  readonly events?: readonly string[];
  readonly busy?: boolean;
  readonly failure?: {
    readonly code: string;
    readonly retryable: boolean;
    readonly message?: {
      readonly key: string;
      readonly text?: string;
      readonly fallback: string;
      readonly values: Readonly<Record<string, string>>;
    };
  };
  /**
   * A block on a report's page (kn-dev spec p11/02 R36): what its data says about itself (`lines`),
   * and, when it has no answer, why and the button that asks for one (sent as `$background`).
   */
  readonly report?: {
    readonly lines: readonly string[];
    readonly stopped: null | { readonly text: string; readonly action: string | null };
  };
  readonly dialog?: {
    readonly title: string | null;
    readonly presentation?: 'dialog' | 'drawer';
    readonly size?: 'sm' | 'md' | 'lg';
  };
  readonly a11y?: Readonly<Record<string, unknown>>;
  readonly text?: string;
  readonly testId: string;
}

interface Place {
  readonly parent: string;
  readonly slot: string;
}

const NO_SLOTS: Readonly<Record<string, readonly string[]>> = Object.freeze({});

function decode(segment: string): string {
  return segment.replaceAll('~1', '/').replaceAll('~0', '~');
}

/** RFC 6902 `add`, `remove` or `replace` at `pointer` in a copy of `target`; the copy is returned. */
function patchValue(target: JsonObject, pointer: string, op: 'add' | 'remove' | 'replace', value?: Json): JsonObject {
  const path = pointer.split('/').slice(1).map(decode);
  const step = (current: Json, depth: number): Json => {
    const name = path[depth] as string;
    const last = depth === path.length - 1;
    if (Array.isArray(current)) {
      const copy = current.slice();
      const index = name === '-' ? copy.length : Number(name);
      if (last) {
        if (op === 'add') copy.splice(index, 0, value as Json);
        else if (op === 'remove') copy.splice(index, 1);
        else copy[index] = value as Json;
      } else {
        copy[index] = step(copy[index] as Json, depth + 1);
      }
      return copy;
    }
    if (current === null || typeof current !== 'object') {
      throw new Error(`render patch: ${pointer} does not reach a container`);
    }
    const copy: JsonObject = { ...current };
    if (last) {
      if (op === 'remove') delete copy[name];
      else copy[name] = value as Json;
    } else {
      copy[name] = step(copy[name] as Json, depth + 1);
    }
    return copy;
  };
  return step(target, 0) as JsonObject;
}

/** Whether decimal generation `a` is older than `b` (both up to 19 digits). */
function older(a: string, b: string): boolean {
  return a.length === b.length ? a < b : a.length < b.length;
}

export class TreeStore {
  private records = new Map<string, NodeRecord>();
  private places = new Map<string, Place>();
  private listeners = new Map<string, Set<() => void>>();
  private everyListeners = new Set<() => void>();
  private changed = new Set<string>();
  private currentGeneration = '0';
  private currentView: { name: string | null; contentHash: string | null } = { name: null, contentHash: null };

  constructor(readonly session: string) {}

  /** The session's generation: a later patch of an older one is dropped (R34). */
  get generation(): string {
    return this.currentGeneration;
  }

  get view(): { readonly name: string | null; readonly contentHash: string | null } {
    return this.currentView;
  }

  node(id: string): NodeRecord | undefined {
    return this.records.get(id);
  }

  /** Hears every change of node `id`'s record; `$root` also hears a new generation. */
  subscribe(id: string, listener: () => void): () => void {
    let set = this.listeners.get(id);
    if (set === undefined) {
      set = new Set();
      this.listeners.set(id, set);
    }
    set.add(listener);
    return () => {
      set.delete(listener);
      if (set.size === 0) this.listeners.delete(id);
    };
  }

  /** Hears every applied patch (a host that reads across nodes: which keys a setup view draws). */
  subscribeAll(listener: () => void): () => void {
    this.everyListeners.add(listener);
    return () => {
      this.everyListeners.delete(listener);
    };
  }

  /** Mounts a whole tree (`UiCore.tree`, for a host that mounts late). */
  reset(tree: RenderTree): void {
    this.currentGeneration = tree.generation;
    this.currentView = tree.view as { name: string | null; contentHash: string | null };
    this.dropAll();
    this.index(tree.root as unknown as JsonObject, undefined);
    this.changed.add('$root');
    this.flush();
  }

  /** Applies one patch of this session, in order; answers false for a dropped older generation. */
  apply(patch: RenderPatch): boolean {
    if (patch.session !== this.session || older(patch.generation, this.currentGeneration)) return false;
    for (const op of patch.ops as unknown as JsonObject[]) this.op(op);
    if (patch.generation !== this.currentGeneration) {
      this.currentGeneration = patch.generation;
      this.changed.add('$root');
    }
    if (patch.view !== undefined) this.currentView = patch.view as { name: string | null; contentHash: string | null };
    this.flush();
    return true;
  }

  /** The tree as `render-tree.v1` nests it, for tests and for a late host. */
  tree(): RenderTree {
    const build = (id: string): JsonObject => {
      const record = this.records.get(id) as NodeRecord;
      const { slots, ...rest } = record;
      const node = { ...rest } as unknown as JsonObject;
      if (record.kind !== 'text') {
        const nested: JsonObject = {};
        for (const [slot, ids] of Object.entries(slots)) nested[slot] = ids.map(build);
        node.slots = nested;
      }
      return node;
    };
    return {
      contractVersion: 1,
      session: this.session,
      generation: this.currentGeneration,
      view: this.currentView,
      root: build('$root'),
    } as unknown as RenderTree;
  }

  private op(op: JsonObject): void {
    const id = op.id as string | undefined;
    switch (op.op) {
      case 'insert': {
        const parent = op.parent as string;
        const slot = op.slot as string;
        const node = op.node as JsonObject;
        this.index(node, { parent, slot });
        this.spliceSlot(parent, slot, (ids) => ids.splice(op.index as number, 0, node.id as string));
        return;
      }
      case 'move': {
        const target = id as string;
        this.detach(target);
        const parent = op.parent as string;
        const slot = op.slot as string;
        this.places.set(target, { parent, slot });
        this.spliceSlot(parent, slot, (ids) => ids.splice(op.index as number, 0, target));
        return;
      }
      case 'remove':
        if (op.path === undefined) {
          this.detach(id as string);
          this.drop(id as string);
        } else {
          this.value(id as string, op.path as string, 'remove');
        }
        return;
      case 'replace':
        if (op.path === undefined) {
          const node = op.node as JsonObject;
          if (id === '$root') {
            this.dropAll();
            this.index(node, undefined);
            this.changed.add('$root');
            return;
          }
          const place = this.places.get(id as string);
          this.drop(id as string);
          this.index(node, place);
          if (place !== undefined && node.id !== id) {
            this.spliceSlot(place.parent, place.slot, (ids) => {
              ids[ids.indexOf(id as string)] = node.id as string;
            });
          }
        } else {
          this.value(id as string, op.path as string, 'replace', op.value as Json);
        }
        return;
      case 'add':
        this.value(id as string, op.path as string, 'add', op.value as Json);
        return;
      default:
        throw new Error(`render patch: unknown op ${String(op.op)}`);
    }
  }

  private value(id: string, path: string, op: 'add' | 'remove' | 'replace', value?: Json): void {
    const record = this.records.get(id);
    if (record === undefined) throw new Error(`render patch: no node ${id}`);
    const { slots, ...rest } = record;
    const next = patchValue(rest as unknown as JsonObject, path, op, value) as unknown as NodeRecord;
    this.records.set(id, Object.freeze({ ...next, slots }));
    this.changed.add(id);
  }

  private spliceSlot(parent: string, slot: string, edit: (ids: string[]) => void): void {
    const record = this.records.get(parent);
    if (record === undefined) throw new Error(`render patch: no node ${parent}`);
    const ids = [...(record.slots[slot] ?? [])];
    edit(ids);
    this.records.set(parent, Object.freeze({ ...record, slots: Object.freeze({ ...record.slots, [slot]: ids }) }));
    this.changed.add(parent);
  }

  private detach(id: string): void {
    const place = this.places.get(id);
    if (place === undefined) return;
    this.spliceSlot(place.parent, place.slot, (ids) => {
      const at = ids.indexOf(id);
      if (at >= 0) ids.splice(at, 1);
    });
    this.places.delete(id);
  }

  private index(node: JsonObject, place: Place | undefined): void {
    const id = node.id as string;
    const { slots, ...rest } = node;
    const ids: Record<string, readonly string[]> = {};
    if (slots !== undefined && slots !== null && typeof slots === 'object' && !Array.isArray(slots)) {
      for (const [slot, children] of Object.entries(slots)) {
        const list = (children as JsonObject[]) ?? [];
        ids[slot] = Object.freeze(list.map((child) => child.id as string));
        for (const child of list) this.index(child, { parent: id, slot });
      }
    }
    this.records.set(
      id,
      Object.freeze({
        ...(rest as unknown as NodeRecord),
        slots: node.kind === 'text' ? NO_SLOTS : Object.freeze(ids),
      }),
    );
    if (place === undefined) this.places.delete(id);
    else this.places.set(id, place);
    this.changed.add(id);
  }

  private drop(id: string): void {
    const record = this.records.get(id);
    if (record === undefined) return;
    for (const children of Object.values(record.slots)) for (const child of children) this.drop(child);
    this.records.delete(id);
    this.places.delete(id);
    this.changed.add(id);
  }

  private dropAll(): void {
    for (const id of this.records.keys()) this.changed.add(id);
    this.records.clear();
    this.places.clear();
  }

  private flush(): void {
    const changed = [...this.changed];
    this.changed.clear();
    for (const id of changed) for (const listener of [...(this.listeners.get(id) ?? [])]) listener();
    if (changed.length > 0) for (const listener of [...this.everyListeners]) listener();
  }
}
