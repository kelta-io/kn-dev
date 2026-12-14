/**
 * The loaded tree of a `kn.tree` (kn-dev spec p2/42 R17, R20, R22, R23): the root list, then each
 * expanded node's list, a page at a time, with child counts; search results in place of it while
 * a term or preset is set; and a reparent write with its revert.
 */
import { type ApiClient, isApiError, type PrincipalPermissions, recordPath, resourceBody } from '@kn/sdk';
import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import type { FieldKind } from '../relative.ts';
import { affectedLists } from './cache.ts';
import { levelOfKey, type TreeLevel } from './levels.ts';
import { kindsWanted, levelFieldKinds, readCounts, readListPage, type SearchCriteria, searchTree } from './load.ts';
import { type ChildList, emptyData, ROOT, searchData, type TreeData } from './model.ts';

export interface TreeDataOptions {
  readonly client: ApiClient;
  readonly permissions: PrincipalPermissions;
  readonly userId: string | null;
  /** The caller's binding node (kn-dev spec p9/13 R5). */
  readonly orgNodeId?: string | null | undefined;
  /** The user's IANA zone a `$today` token is read in; default the runtime's (kn-dev spec p8/18 R15). */
  readonly timeZone?: string | undefined;
  readonly pageSize: number;
  readonly searchLimit: number;
  /** Expanded keys to restore (R25): their lists load as their parents' do. */
  readonly initialExpanded: readonly string[];
}

export interface MoveFailure {
  readonly code: string | null;
  readonly detail: string | null;
}

export interface TreeDataState {
  readonly data: TreeData;
  readonly expanded: ReadonlySet<string>;
  readonly searching: boolean;
  readonly searchPending: boolean;
  readonly truncated: boolean;
  readonly searchFailed: boolean;
  readonly rootFailed: boolean;
  setExpanded(key: string, open: boolean): void;
  /** Reads `key`'s first page ahead of an expand (focus, R17). */
  prefetch(key: string): void;
  expandAll(keys: readonly string[]): void;
  more(parent: string): void;
  retry(parent: string): void;
  /** Reads again the lists a change of `collection` touches (a realtime frame: no lookups). */
  changed(collection: string): void;
  /** Writes `key`'s parent lookup to `target` with one `PATCH`; reverts and rejects on refusal. */
  move(key: string, target: string): Promise<MoveFailure | null>;
}

/** The tie a move writes: the dragged level's lookup to the target's level (R22), or null. */
export function moveField(
  levels: readonly TreeLevel[],
  key: string,
  target: string,
): {
  readonly level: TreeLevel;
  readonly field: string;
  readonly targetLevel: TreeLevel;
  readonly clear?: string;
} | null {
  const level = levels.find((each) => each.key === levelOfKey(key));
  const targetLevel = levels.find((each) => each.key === levelOfKey(target));
  if (level === undefined || targetLevel === undefined || key === target) {
    return null;
  }
  if (targetLevel.key === level.key && level.recursive !== undefined) {
    return { level, field: level.recursive, targetLevel };
  }
  if (level.parent !== undefined && targetLevel.key === level.parent.level) {
    // A recursive level's node moved under a parent-level node becomes one of its roots.
    return level.recursive === undefined
      ? { level, field: level.parent.field, targetLevel }
      : { level, field: level.parent.field, targetLevel, clear: level.recursive };
  }
  return null;
}

function withList(data: TreeData, parent: string, list: ChildList): TreeData {
  const children = new Map(data.children);
  children.set(parent, list);
  return { ...data, children };
}

export function useTreeData(
  levels: readonly TreeLevel[] | undefined,
  options: TreeDataOptions,
  criteria: SearchCriteria,
): TreeDataState {
  const { client, permissions, userId, orgNodeId, pageSize, searchLimit, timeZone } = options;
  const [data, setData] = useState<TreeData>(emptyData);
  const [expanded, setExpandedSet] = useState<ReadonlySet<string>>(() => new Set(options.initialExpanded));
  const [rootFailed, setRootFailed] = useState(false);
  const dataRef = useRef(data);
  const expandedRef = useRef(expanded);
  const pages = useRef(new Map<string, number[]>());
  const reads = useRef(new Map<string, boolean[]>());
  const inFlight = useRef(new Set<string>());
  const generation = useRef(0);

  const commit = useCallback((next: (old: TreeData) => TreeData) => {
    dataRef.current = next(dataRef.current);
    setData(dataRef.current);
  }, []);

  // A `$today` token binds by its field's kind (kn-dev spec p8/18 R15): read those definitions
  // first. A level with no such token needs none.
  const [kinds, setKinds] = useState<{
    readonly levels: readonly TreeLevel[];
    readonly map: ReadonlyMap<string, FieldKind>;
  } | null>(null);
  useEffect(() => {
    if (levels === undefined || kindsWanted(levels).length === 0) {
      return undefined;
    }
    const controller = new AbortController();
    levelFieldKinds(client, levels, controller.signal)
      .catch(() => new Map<string, FieldKind>())
      .then((map) => {
        if (!controller.signal.aborted) {
          setKinds({ levels, map });
        }
      });
    return () => controller.abort();
  }, [client, levels]);
  const kindsReady = levels === undefined || kindsWanted(levels).length === 0 || kinds?.levels === levels;
  const levelKinds = kinds !== null && kinds.levels === levels ? kinds.map : undefined;

  const context = useMemo(
    () =>
      levels === undefined || !kindsReady
        ? undefined
        : { client, levels, permissions, userId, orgNodeId, timeZone, kinds: levelKinds },
    [client, levels, permissions, userId, orgNodeId, timeZone, kindsReady, levelKinds],
  );

  const load = useCallback(
    async (parent: string, mode: 'first' | 'next' | 'reload'): Promise<void> => {
      if (context === undefined || (mode !== 'reload' && inFlight.current.has(parent))) {
        return;
      }
      const run = generation.current;
      inFlight.current.add(parent);
      const current = dataRef.current.children.get(parent);
      const before = pages.current.get(parent) ?? [];
      const wanted =
        mode === 'next' ? before.map((page, index) => (reads.current.get(parent)?.[index] ? page + 1 : 0)) : [];
      commit((old) =>
        withList(old, parent, {
          nodes: current?.nodes ?? [],
          more: current?.more ?? false,
          loading: true,
          total: current?.total,
        }),
      );
      try {
        // One instant per load (R16): the page and its child counts bind the same values.
        const loadContext = { ...context, now: new Date().toISOString() };
        const { page, reads: more } = await readListPage(loadContext, parent, wanted, pageSize);
        if (run !== generation.current) {
          return;
        }
        pages.current.set(
          parent,
          mode === 'next'
            ? before.map((number, index) => (wanted[index] === 0 ? number : (wanted[index] ?? number)))
            : more.map(() => 1),
        );
        reads.current.set(parent, [...more]);
        const counts = await readCounts(loadContext, page.nodes);
        if (run !== generation.current) {
          return;
        }
        commit((old) => {
          const nodes = new Map(old.nodes);
          for (const node of page.nodes) {
            nodes.set(node.key, node);
          }
          const merged = new Map(old.counts);
          for (const [key, count] of counts) {
            merged.set(key, count);
          }
          const keys = page.nodes.map((node) => node.key);
          const list: ChildList = {
            nodes:
              mode === 'next'
                ? [
                    ...(old.children.get(parent)?.nodes ?? []),
                    ...keys.filter((key) => !(old.children.get(parent)?.nodes ?? []).includes(key)),
                  ]
                : keys,
            more: page.more,
            loading: false,
            total: page.total,
          };
          return withList({ ...old, nodes, counts: merged }, parent, list);
        });
        // Restored expansion (R25): an expanded node in this page loads its own list.
        for (const node of page.nodes) {
          if (expandedRef.current.has(node.key) && !dataRef.current.children.has(node.key) && !node.leaf) {
            void load(node.key, 'first');
          }
        }
      } catch {
        if (run !== generation.current) {
          return;
        }
        if (parent === ROOT) {
          setRootFailed(true);
        }
        commit((old) =>
          withList(old, parent, { nodes: current?.nodes ?? [], more: false, loading: false, error: true }),
        );
      } finally {
        inFlight.current.delete(parent);
      }
    },
    [context, pageSize, commit],
  );

  // A new definition starts over.
  useEffect(() => {
    generation.current += 1;
    pages.current.clear();
    reads.current.clear();
    inFlight.current.clear();
    dataRef.current = emptyData();
    setData(dataRef.current);
    setRootFailed(false);
    if (context !== undefined) {
      void load(ROOT, 'first');
    }
  }, [context, load]);

  const setExpanded = useCallback(
    (key: string, open: boolean) => {
      const next = new Set(expandedRef.current);
      if (open) {
        next.add(key);
      } else {
        next.delete(key);
      }
      expandedRef.current = next;
      setExpandedSet(next);
      if (open && !dataRef.current.children.has(key)) {
        void load(key, 'first');
      }
    },
    [load],
  );

  const expandAll = useCallback(
    (keys: readonly string[]) => {
      const next = new Set(expandedRef.current);
      for (const key of keys) {
        next.add(key);
      }
      expandedRef.current = next;
      setExpandedSet(next);
      for (const key of keys) {
        if (!dataRef.current.children.has(key)) {
          void load(key, 'first');
        }
      }
    },
    [load],
  );

  const changed = useCallback(
    (collection: string) => {
      if (levels === undefined) {
        return;
      }
      for (const parent of affectedLists(levels, dataRef.current, { collection, recordId: '', op: 'UPDATED' })) {
        void load(parent, 'reload');
      }
    },
    [levels, load],
  );

  const move = useCallback(
    async (key: string, target: string): Promise<MoveFailure | null> => {
      const tie = levels === undefined ? null : moveField(levels, key, target);
      if (tie === null || levels === undefined) {
        return { code: null, detail: null };
      }
      const before = dataRef.current;
      const id = key.slice(key.indexOf('/') + 1);
      const targetId = target.slice(target.indexOf('/') + 1);
      // Optimistic: the node leaves its list and joins the target's, if loaded (R22).
      commit((old) => {
        const children = new Map(old.children);
        for (const [parent, list] of children) {
          if (list.nodes.includes(key)) {
            children.set(parent, { ...list, nodes: list.nodes.filter((each) => each !== key) });
          }
        }
        const into = children.get(target);
        if (into !== undefined) {
          children.set(target, { ...into, nodes: [...into.nodes, key] });
        }
        const counts = new Map(old.counts);
        counts.set(target, (counts.get(target) ?? 0) + 1);
        return { ...old, children, counts };
      });
      const relationships: Record<string, { type: string; id: string } | null> = {
        [tie.field]: { type: tie.targetLevel.collection, id: targetId },
      };
      if (tie.clear !== undefined) {
        relationships[tie.clear] = null;
      }
      try {
        await client.patch(
          `${recordPath(tie.level.collection)}/${encodeURIComponent(id)}`,
          resourceBody(tie.level.collection, { attributes: {}, relationships }, id),
        );
      } catch (error) {
        dataRef.current = before;
        setData(before);
        return isApiError(error)
          ? { code: error.errors[0]?.code ?? null, detail: error.errors[0]?.detail ?? error.message }
          : { code: null, detail: null };
      }
      const lookups: Record<string, string | null> = { [tie.field]: targetId };
      if (tie.clear !== undefined) {
        lookups[tie.clear] = null;
      }
      for (const parent of affectedLists(levels, before, {
        collection: tie.level.collection,
        recordId: id,
        op: 'UPDATED',
        lookups,
      })) {
        void load(parent, 'reload');
      }
      if (!before.children.has(target)) {
        // The new parent's list was never read: its count now says it has children.
        commit((old) => ({
          ...old,
          counts: new Map(old.counts).set(target, Math.max(1, old.counts.get(target) ?? 1)),
        }));
      }
      return null;
    },
    [levels, client, commit, load],
  );

  // Search (R20, C6): on the server, in place of the loaded tree while a term or preset is set.
  const term = criteria.term.trim();
  const presetLevel = criteria.preset?.level;
  const presetStatuses = criteria.preset?.statuses.join(',');
  const searching = term !== '' || presetLevel !== undefined;
  const [search, setSearch] = useState<{
    readonly data: TreeData;
    readonly expanded: ReadonlySet<string>;
    readonly truncated: boolean;
  } | null>(null);
  const [searchPending, setSearchPending] = useState(false);
  const [searchFailed, setSearchFailed] = useState(false);
  useEffect(() => {
    if (!searching || context === undefined) {
      setSearch(null);
      setSearchPending(false);
      setSearchFailed(false);
      return undefined;
    }
    const controller = new AbortController();
    setSearchPending(true);
    setSearchFailed(false);
    const preset =
      presetLevel === undefined ? undefined : { level: presetLevel, statuses: (presetStatuses ?? '').split(',') };
    searchTree({ ...context, signal: controller.signal }, { term, preset }, searchLimit)
      .then((result) => {
        if (!controller.signal.aborted) {
          setSearch({ ...searchData(result.hits), truncated: result.truncated });
          setSearchPending(false);
        }
      })
      .catch(() => {
        if (!controller.signal.aborted) {
          setSearchFailed(true);
          setSearchPending(false);
        }
      });
    return () => controller.abort();
  }, [searching, context, term, presetLevel, presetStatuses, searchLimit]);

  const [searchExpanded, setSearchExpanded] = useState<ReadonlySet<string> | null>(null);
  useEffect(() => setSearchExpanded(search?.expanded ?? null), [search]);

  if (searching) {
    const shown = searchExpanded ?? new Set<string>();
    return {
      data: search?.data ?? { ...emptyData(), children: new Map([[ROOT, { nodes: [], more: false, loading: true }]]) },
      expanded: shown,
      searching: true,
      searchPending,
      truncated: search?.truncated ?? false,
      searchFailed,
      rootFailed: false,
      setExpanded: (key, open) => {
        const next = new Set(shown);
        if (open) next.add(key);
        else next.delete(key);
        setSearchExpanded(next);
      },
      prefetch: () => {},
      expandAll: (keys) => setSearchExpanded(new Set([...shown, ...keys])),
      more: () => {},
      retry: () => {},
      changed,
      move,
    };
  }
  return {
    data,
    expanded,
    searching: false,
    searchPending: false,
    truncated: false,
    searchFailed: false,
    rootFailed,
    setExpanded,
    prefetch: (key) => {
      if (!dataRef.current.children.has(key)) void load(key, 'first');
    },
    expandAll,
    more: (parent) => void load(parent, 'next'),
    retry: (parent) => {
      if (parent === ROOT) setRootFailed(false);
      void load(parent, 'first');
    },
    changed,
    move,
  };
}
