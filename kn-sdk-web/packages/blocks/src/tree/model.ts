/**
 * The tree's row model (kn-dev spec p2/42 R18, R19, R21, C10): pure TypeScript, no React and no
 * DOM, so the native renderers reuse it unchanged (plan W3). The loaded tree is a map of nodes and
 * a map of child lists by parent key; `visibleRows` flattens what is expanded into the rows a
 * virtualized list draws, with the ARIA tree pattern's level, set size and position on each.
 * kn-protocol's `ui/conformance/tree/*.json` fixtures pin every function here.
 */

/** The root's parent key: the root level's list is `children.get(ROOT)`. */
export const ROOT = '';

export interface TreeNode {
  /** `<level>/<id>`: unique across levels, since two collections may share an id. */
  readonly key: string;
  readonly level: string;
  readonly id: string;
  readonly label: string;
  readonly badge?: string | undefined;
  readonly status?: string | undefined;
  /** The level can hold no children (no later level names it, and it does not recurse). */
  readonly leaf: boolean;
}

export interface ChildList {
  /** Node keys, in the server's order (R2). */
  readonly nodes: readonly string[];
  /** A further page exists: the list ends in a "Show more" row (R17). */
  readonly more: boolean;
  /** A page of this list is being read. */
  readonly loading: boolean;
  /** The list's total, when the server said; `aria-setsize` takes it (R19). */
  readonly total?: number | undefined;
  readonly error?: boolean | undefined;
}

export interface TreeData {
  readonly nodes: ReadonlyMap<string, TreeNode>;
  readonly children: ReadonlyMap<string, ChildList>;
  /** Child counts from `_aggregate` (R16); absent means not known yet. */
  readonly counts: ReadonlyMap<string, number>;
}

export type TreeRow =
  | {
      readonly kind: 'node';
      readonly key: string;
      readonly node: TreeNode;
      /** `aria-level`: 1 for a root. */
      readonly depth: number;
      readonly expanded: boolean;
      readonly hasChildren: boolean;
      readonly loading: boolean;
      readonly setsize: number;
      readonly posinset: number;
      readonly parent: string;
    }
  | {
      readonly kind: 'more';
      readonly key: string;
      readonly parent: string;
      readonly depth: number;
      readonly loading: boolean;
    }
  | { readonly kind: 'loading'; readonly key: string; readonly parent: string; readonly depth: number }
  | { readonly kind: 'error'; readonly key: string; readonly parent: string; readonly depth: number };

export const nodeKey = (level: string, id: string): string => `${level}/${id}`;

export function emptyData(): TreeData {
  return { nodes: new Map(), children: new Map(), counts: new Map() };
}

/** Whether a node may have children: unknown counts keep the expander until the read says. */
export function hasChildren(data: TreeData, key: string): boolean {
  const node = data.nodes.get(key);
  if (node === undefined || node.leaf) {
    return false;
  }
  const list = data.children.get(key);
  if (list !== undefined && !list.loading && !list.more && !list.error) {
    return list.nodes.length > 0;
  }
  const count = data.counts.get(key);
  return count === undefined || count > 0;
}

export interface RowOptions {
  /** Keys never shown, with everything under them (`kn.tree-select`'s own record, R24). */
  readonly hidden?: ReadonlySet<string> | undefined;
}

/** The visible rows, depth first: an expanded node's children follow it (R18). */
export function visibleRows(data: TreeData, expanded: ReadonlySet<string>, options: RowOptions = {}): TreeRow[] {
  const rows: TreeRow[] = [];
  const hidden = options.hidden ?? new Set<string>();
  const seen = new Set<string>();
  const walk = (parent: string, depth: number): void => {
    const list = data.children.get(parent);
    if (list === undefined) {
      rows.push({ kind: 'loading', key: `${parent}#loading`, parent, depth });
      return;
    }
    const shown = list.nodes.filter((key) => !hidden.has(key) && data.nodes.has(key) && !seen.has(key));
    if (shown.length === 0 && list.loading) {
      rows.push({ kind: 'loading', key: `${parent}#loading`, parent, depth });
      return;
    }
    const setsize = Math.max(shown.length, (list.total ?? 0) - (list.nodes.length - shown.length));
    shown.forEach((key, index) => {
      // A cycle in loaded data never loops (R14's client side).
      seen.add(key);
      const node = data.nodes.get(key) as TreeNode;
      const children = hasChildren(data, key);
      const open = children && expanded.has(key);
      const childList = data.children.get(key);
      rows.push({
        kind: 'node',
        key,
        node,
        depth,
        expanded: open,
        hasChildren: children,
        loading: childList?.loading === true,
        setsize,
        posinset: index + 1,
        parent,
      });
      if (open) {
        walk(key, depth + 1);
      }
    });
    if (list.error === true) {
      rows.push({ kind: 'error', key: `${parent}#error`, parent, depth });
    } else if (list.more) {
      rows.push({ kind: 'more', key: `${parent}#more`, parent, depth, loading: list.loading });
    }
  };
  walk(ROOT, 1);
  return rows;
}

/** Every loaded node under `key`, depth first (not `key` itself). */
export function loadedDescendants(data: TreeData, key: string): string[] {
  const out: string[] = [];
  const seen = new Set<string>([key]);
  const stack = [...(data.children.get(key)?.nodes ?? [])].reverse();
  while (stack.length > 0) {
    const next = stack.pop() as string;
    if (seen.has(next)) {
      continue;
    }
    seen.add(next);
    out.push(next);
    stack.push(...[...(data.children.get(next)?.nodes ?? [])].reverse());
  }
  return out;
}

/** True when `key` or a loaded node under it may have children that are not loaded. */
export function hasUnloaded(data: TreeData, key: string): boolean {
  return [key, ...loadedDescendants(data, key)].some((each) => {
    if (!hasChildren(data, each)) {
      return false;
    }
    const list = data.children.get(each);
    return list === undefined || list.more || list.loading;
  });
}

export type CheckState = 'checked' | 'unchecked' | 'mixed';

/** A checkbox's state: `mixed` when some, not all, of its loaded subtree is checked. */
export function checkState(data: TreeData, checked: ReadonlySet<string>, key: string): CheckState {
  const below = loadedDescendants(data, key);
  if (below.length === 0) {
    return checked.has(key) ? 'checked' : 'unchecked';
  }
  const all = [key, ...below];
  const count = all.filter((each) => checked.has(each)).length;
  return count === all.length ? 'checked' : count === 0 ? 'unchecked' : 'mixed';
}

export interface CheckResult {
  readonly checked: ReadonlySet<string>;
  /** Unloaded descendants exist under a checked node, so `ids` is not the whole subtree (R21). */
  readonly partial: boolean;
}

/** Checking a node checks its loaded descendants; unchecking clears them (R21). */
export function toggleCheck(data: TreeData, checked: ReadonlySet<string>, key: string): CheckResult {
  const next = new Set(checked);
  const subtree = [key, ...loadedDescendants(data, key)];
  const on = checkState(data, checked, key) !== 'checked';
  for (const each of subtree) {
    if (on) {
      next.add(each);
    } else {
      next.delete(each);
    }
  }
  return { checked: next, partial: partialOf(data, next) };
}

/** Whether any checked node has descendants that are not loaded. */
export function partialOf(data: TreeData, checked: ReadonlySet<string>): boolean {
  return [...checked].some((key) => data.nodes.has(key) && hasUnloaded(data, key));
}

export type KeyEffect =
  | { readonly type: 'focus'; readonly index: number }
  | { readonly type: 'expand'; readonly key: string }
  | { readonly type: 'collapse'; readonly key: string }
  | { readonly type: 'expandSiblings'; readonly keys: readonly string[] }
  | { readonly type: 'activate'; readonly index: number }
  | { readonly type: 'none' };

/**
 * The WAI-ARIA tree pattern's keys (R19): Up and Down move, Right expands or enters, Left
 * collapses or goes to the parent, Home and End, `*` expands the siblings, Enter and Space
 * activate. A printable character is type-ahead (`typeAhead`).
 */
export function keyEffect(rows: readonly TreeRow[], index: number, key: string): KeyEffect {
  const row = rows[index];
  if (row === undefined) {
    return rows.length > 0 && (key === 'ArrowDown' || key === 'Home') ? { type: 'focus', index: 0 } : { type: 'none' };
  }
  switch (key) {
    case 'ArrowDown':
      return index + 1 < rows.length ? { type: 'focus', index: index + 1 } : { type: 'none' };
    case 'ArrowUp':
      return index > 0 ? { type: 'focus', index: index - 1 } : { type: 'none' };
    case 'Home':
      return { type: 'focus', index: 0 };
    case 'End':
      return { type: 'focus', index: rows.length - 1 };
    case 'ArrowRight':
      if (row.kind !== 'node' || !row.hasChildren) {
        return { type: 'none' };
      }
      if (!row.expanded) {
        return { type: 'expand', key: row.key };
      }
      return rows[index + 1]?.parent === row.key ? { type: 'focus', index: index + 1 } : { type: 'none' };
    case 'ArrowLeft': {
      if (row.kind === 'node' && row.expanded) {
        return { type: 'collapse', key: row.key };
      }
      const parent = rows.findIndex((each) => each.key === row.parent);
      return parent >= 0 ? { type: 'focus', index: parent } : { type: 'none' };
    }
    case '*': {
      const keys = rows
        .filter((each) => each.kind === 'node' && each.parent === row.parent && each.hasChildren && !each.expanded)
        .map((each) => each.key);
      return keys.length > 0 ? { type: 'expandSiblings', keys } : { type: 'none' };
    }
    case 'Enter':
    case ' ':
      return { type: 'activate', index };
    default:
      return { type: 'none' };
  }
}

/** The next node row after `from` whose label starts with `text`, wrapping; -1 for none. */
export function typeAhead(rows: readonly TreeRow[], from: number, text: string): number {
  const wanted = text.toLocaleLowerCase();
  if (wanted === '') {
    return -1;
  }
  for (let step = 1; step <= rows.length; step += 1) {
    const index = (from + step) % rows.length;
    const row = rows[index];
    if (row?.kind === 'node' && row.node.label.toLocaleLowerCase().startsWith(wanted)) {
      return index;
    }
  }
  return -1;
}

/** The window of rows a virtualized list draws: the rows in view plus `overscan` each side (R18). */
export function rowWindow(
  count: number,
  scrollTop: number,
  viewport: number,
  rowHeight: number,
  overscan: number,
): { readonly start: number; readonly end: number } {
  if (count === 0 || rowHeight <= 0) {
    return { start: 0, end: 0 };
  }
  const first = Math.floor(Math.max(0, scrollTop) / rowHeight);
  const last = Math.ceil((Math.max(0, scrollTop) + Math.max(0, viewport)) / rowHeight);
  return { start: Math.max(0, first - overscan), end: Math.min(count, last + overscan) };
}

/** The ancestor keys of `key` in loaded data, root first. */
export function pathOf(data: TreeData, key: string): string[] {
  const parents = new Map<string, string>();
  for (const [parent, list] of data.children) {
    for (const child of list.nodes) {
      if (!parents.has(child)) {
        parents.set(child, parent);
      }
    }
  }
  const path: string[] = [];
  const seen = new Set<string>([key]);
  let current = parents.get(key);
  while (current !== undefined && current !== ROOT && !seen.has(current)) {
    seen.add(current);
    path.unshift(current);
    current = parents.get(current);
  }
  return path;
}

/** Search results (R20) as tree data: each hit under its fetched path, ancestors expanded. */
export function searchData(hits: readonly { readonly node: TreeNode; readonly path: readonly TreeNode[] }[]): {
  readonly data: TreeData;
  readonly expanded: ReadonlySet<string>;
} {
  const nodes = new Map<string, TreeNode>();
  const children = new Map<string, string[]>();
  const expanded = new Set<string>();
  const add = (parent: string, key: string): void => {
    const list = children.get(parent) ?? [];
    if (!list.includes(key)) {
      list.push(key);
    }
    children.set(parent, list);
  };
  for (const hit of hits) {
    let parent = ROOT;
    for (const step of [...hit.path, hit.node]) {
      nodes.set(step.key, step);
      add(parent, step.key);
      if (step !== hit.node) {
        expanded.add(step.key);
      }
      parent = step.key;
    }
  }
  const byLabel = (a: string, b: string): number =>
    (nodes.get(a)?.label ?? '').localeCompare(nodes.get(b)?.label ?? '');
  const lists = new Map<string, ChildList>();
  for (const [parent, keys] of children) {
    lists.set(parent, { nodes: [...keys].sort(byLabel), more: false, loading: false });
  }
  if (!lists.has(ROOT)) {
    lists.set(ROOT, { nodes: [], more: false, loading: false });
  }
  // In search results only the hits' paths are known: a node without a list here shows no children.
  const counts = new Map<string, number>();
  for (const key of nodes.keys()) {
    counts.set(key, lists.get(key)?.nodes.length ?? 0);
  }
  return { data: { nodes, children: lists, counts }, expanded };
}
