/**
 * `kn.tree` (kn-dev spec p2/42 R1–R8, R17–R25): a tree a `ui-hierarchies` row defines, read a
 * level at a time and drawn as a flat, virtualized row list with the WAI-ARIA tree pattern.
 *
 * In a view, `TreeNode` draws the shared core's `render-models/kn.tree.v1` (kn-dev spec p2/46
 * R25, R51): the core reads, keeps expansion, focus, selection, search and the stored state, and
 * decides each key; this keeps only the DOM scroll position of the 32 px row window.
 *
 * Outside a view (`kn.tree-select`, the hierarchy page, the "Move to…" picker), `Tree` reads
 * itself: the row model is `tree/model.ts`, the reads `tree/load.ts`, the loaded state
 * `tree/useTreeData.ts`. Both draw their rows with `TreeRowView`.
 */
import type { RenderModelTree } from '@kn/protocol';
import { fieldValue, type JsonApiListDocument, recordPath } from '@kn/sdk';
import { recordKeys, useApi } from '@kn/sdk/react';
import { Button, Checkbox, Dialog, ErrorMessage, Icon, Select, Skeleton, useT } from '@kn/ui';
import { useQuery, useQueryClient } from '@tanstack/react-query';
import {
  type DragEvent,
  type KeyboardEvent,
  type ReactNode,
  useCallback,
  useEffect,
  useId,
  useMemo,
  useRef,
  useState,
} from 'react';
import { useBlocks, useHeldCollection } from './context.tsx';
import { fieldVisibility, objectPermission } from './fields.ts';
import { SearchBox } from './SearchBox.tsx';
import { idOfKey, levelOfKey, type TreeLevel } from './tree/levels.ts';
import {
  checkState,
  keyEffect,
  loadedDescendants,
  partialOf,
  pathOf,
  ROOT,
  rowWindow,
  type TreeRow,
  toggleCheck,
  typeAhead,
  visibleRows,
} from './tree/model.ts';
import { initialPreference, type TreePreference, writeTreePreference } from './tree/preferences.ts';
import { moveField, useTreeData } from './tree/useTreeData.ts';
import type { ViewComponentProps } from './view-runtime/registry.tsx';

export type TreeSelection = 'none' | 'single' | 'multi' | 'checkbox';

/** What a selection says (R21): the chosen node's level and id, every chosen id, and `partial`. */
export interface TreeSelectPayload {
  readonly level: string;
  readonly collection: string;
  readonly id: string;
  readonly ids: readonly string[];
  /** Checkbox selection only: a checked node has descendants that are not loaded. */
  readonly partial: boolean;
}

export interface TreePreset {
  readonly key: string;
  readonly label: string;
  readonly level: string;
  readonly statuses: readonly string[];
}

export interface TreeProps {
  /** The `ui-hierarchies` row, by name. */
  readonly hierarchy: string;
  readonly selection?: TreeSelection | undefined;
  /**
   * In a view, the state entry the core writes the selected id to (comma-joined ids with multi or
   * checkbox). `Tree` outside a view writes no state: its host takes `onSelect`.
   */
  readonly state?: string | undefined;
  /** In a view, the state entry the core writes the selected node's level key to. */
  readonly levelState?: string | undefined;
  /** In a view, the state entry the core writes the selected node's collection to. */
  readonly collectionState?: string | undefined;
  /** Each level's page size (R17), clamped to `query.page-size.max-http`. */
  readonly pageSize?: number | undefined;
  /** The most matches search reads per level (R20). */
  readonly searchLimit?: number | undefined;
  readonly search?: boolean | undefined;
  /** Drag to reparent and "Move to…" (R22). */
  readonly reparent?: boolean | undefined;
  /** The selected node's ancestor path above the tree (R5). */
  readonly breadcrumbs?: boolean | undefined;
  /** Presets (R8): a level's nodes whose `status` is one of `statuses`, with their paths. */
  readonly presets?: readonly TreePreset[] | undefined;
  /** The key the user's state is kept under (R25); absent, the hierarchy's name. Empty: kept nowhere. */
  readonly persistKey?: string | undefined;
  /** The row list's height in pixels. */
  readonly height?: number | undefined;
  /** Code only: called with each selection. */
  readonly onSelect?: ((payload: TreeSelectPayload | null) => void) | undefined;
  /** Code only: node keys never shown, with their subtrees (`kn.tree-select`'s own record, R24). */
  readonly hidden?: ReadonlySet<string> | undefined;
  /** Code only: only these levels can be selected; others only expand. */
  readonly selectableLevels?: readonly string[] | undefined;
  /** Code only: the selected node key to start with (over the stored one). */
  readonly selected?: string | null | undefined;
  /** Code only: levels a host builds itself (`kn.tree-select`'s one recursive level); no `ui-hierarchies` read. */
  readonly levels?: readonly TreeLevel[] | undefined;
  readonly testId?: string | undefined;
}

const ROW_HEIGHT = 32;
const OVERSCAN = 10;
const INDENT = 16;
const PERSIST_DELAY_MS = 800;
const TYPE_AHEAD_MS = 500;
const DEFAULT_HEIGHT = 480;
const DEFAULT_PAGE = 50;

interface HierarchyRow {
  readonly displayName: string;
  readonly levels: readonly TreeLevel[];
}

function hierarchyOf(document: JsonApiListDocument | undefined): HierarchyRow | null | undefined {
  if (document === undefined) {
    return undefined;
  }
  const row = document.data[0];
  if (row === undefined) {
    return null;
  }
  const levels = fieldValue(row, 'levels');
  const displayName = fieldValue(row, 'displayName');
  return Array.isArray(levels) && levels.length > 0
    ? { displayName: typeof displayName === 'string' ? displayName : '', levels: levels as TreeLevel[] }
    : null;
}

/** The `ui-hierarchies` row named `name`, read through the records API like any config row. */
export function useHierarchy(name: string) {
  const client = useApi();
  const query: [string, string][] = [['filter[name][eq]', name]];
  return useQuery({
    queryKey: recordKeys.list(client.slug, 'ui-hierarchies', query),
    queryFn: async ({ signal }) =>
      (await client.get<JsonApiListDocument>(recordPath('ui-hierarchies'), { query, signal })).data,
    enabled: name !== '',
    staleTime: 60_000,
  });
}

/**
 * Holds one level's collection on the realtime registry (R23). Its query, under the collection's
 * list key, makes no request: when the shell invalidates the collection, it runs again and the
 * tree reads the loaded lists of that collection again.
 */
function LevelWatch({
  collection,
  name,
  onChange,
}: {
  collection: string;
  name: string;
  onChange: (c: string) => void;
}) {
  const client = useApi();
  useHeldCollection(collection);
  const watch = useQuery({
    queryKey: recordKeys.list(client.slug, collection, [['kn.tree', name]]),
    queryFn: () => Promise.resolve(Date.now()),
    staleTime: Number.POSITIVE_INFINITY,
  });
  const first = useRef<number | undefined>(undefined);
  useEffect(() => {
    if (watch.data === undefined) {
      return;
    }
    if (first.current === undefined) {
      first.current = watch.data;
      return;
    }
    if (watch.data !== first.current) {
      first.current = watch.data;
      onChange(collection);
    }
  }, [watch.data, collection, onChange]);
  return null;
}

export function Tree(props: TreeProps): ReactNode {
  const definition = useHierarchy(props.levels === undefined ? props.hierarchy : '');
  const t = useT();
  const testId = props.testId ?? 'tree';
  if (props.levels !== undefined) {
    return <LoadedTree {...props} testId={testId} levels={props.levels} label={props.hierarchy} />;
  }
  const hierarchy = hierarchyOf(definition.data);
  if (definition.isError) {
    return (
      <ErrorMessage
        title={t('blocks.tree.loadError')}
        onRetry={() => void definition.refetch()}
        retryLabel={t('blocks.tree.retry')}
        testId={`${testId}-error`}
      />
    );
  }
  if (hierarchy === undefined) {
    return <Skeleton className="h-8 w-full" data-testid={`${testId}-loading`} />;
  }
  if (hierarchy === null) {
    return (
      <p role="alert" data-testid={`${testId}-missing`}>
        {t('blocks.tree.missing', { name: props.hierarchy })}
      </p>
    );
  }
  return (
    <LoadedTree {...props} testId={testId} levels={hierarchy.levels} label={hierarchy.displayName || props.hierarchy} />
  );
}

function LoadedTree({
  hierarchy,
  levels,
  label,
  selection = 'single',
  pageSize = DEFAULT_PAGE,
  searchLimit = DEFAULT_PAGE,
  search = true,
  reparent = false,
  breadcrumbs = false,
  presets = [],
  persistKey,
  height = DEFAULT_HEIGHT,
  onSelect,
  hidden,
  selectableLevels,
  selected: startSelected,
  testId,
}: TreeProps & { readonly levels: readonly TreeLevel[]; readonly label: string; readonly testId: string }): ReactNode {
  const t = useT();
  const client = useApi();
  const queries = useQueryClient();
  const { permissions, userId, orgNodeId, settings } = useBlocks();
  const id = useId();
  const storeKey = persistKey ?? hierarchy;
  const cacheKey = useMemo(() => ['kn', client.slug, 'tree-state', storeKey], [client.slug, storeKey]);
  // The stored state is the starting point only: later writes are this component's own.
  const [stored] = useState<TreePreference | null>(() =>
    storeKey === '' ? null : (queries.getQueryData<TreePreference>(cacheKey) ?? initialPreference(settings, storeKey)),
  );
  const maxSize = typeof settings['query.page-size.max-http'] === 'number' ? settings['query.page-size.max-http'] : 200;
  const size = Math.max(1, Math.min(pageSize, maxSize));
  const [term, setTerm] = useState('');
  const [presetKey, setPresetKey] = useState('');
  const preset = presets.find((each) => each.key === presetKey);
  const tree = useTreeData(
    levels,
    { client, permissions, userId, orgNodeId, pageSize: size, searchLimit, initialExpanded: stored?.expanded ?? [] },
    { term, preset: preset === undefined ? undefined : { level: preset.level, statuses: preset.statuses } },
  );
  const rows = useMemo(() => visibleRows(tree.data, tree.expanded, { hidden }), [tree.data, tree.expanded, hidden]);
  const [selectedKey, setSelectedKey] = useState<string | null>(startSelected ?? stored?.selected ?? null);
  const [checked, setChecked] = useState<ReadonlySet<string>>(() => new Set());
  const [focus, setFocus] = useState(0);
  const [scrollTop, setScrollTop] = useState(stored?.scroll ?? 0);
  const [moveError, setMoveError] = useState<string | null>(null);
  const [moving, setMoving] = useState<string | null>(null);
  const [dragging, setDragging] = useState<string | null>(null);
  const list = useRef<HTMLDivElement>(null);
  const typed = useRef<{ text: string; at: number }>({ text: '', at: 0 });

  // R25: the expanded nodes, the selection and the scroll go to the user's own setting.
  useEffect(() => {
    if (storeKey === '' || tree.searching) {
      return undefined;
    }
    const preference: TreePreference = {
      expanded: [...tree.expanded],
      selected: selectedKey,
      scroll: Math.round(scrollTop),
    };
    const previous = queries.getQueryData<TreePreference>(cacheKey);
    if (previous !== undefined && JSON.stringify(previous) === JSON.stringify(preference)) {
      return undefined;
    }
    if (previous === undefined && stored !== null && JSON.stringify(stored) === JSON.stringify(preference)) {
      return undefined;
    }
    const timer = setTimeout(() => {
      queries.setQueryData(cacheKey, preference);
      writeTreePreference(client, storeKey, preference).catch(() => {
        // Not kept: the tree still works; the next change tries again.
      });
    }, PERSIST_DELAY_MS);
    return () => clearTimeout(timer);
  }, [tree.expanded, selectedKey, scrollTop, storeKey, tree.searching, client, queries, cacheKey, stored]);

  // The stored scroll is restored once the rows are there.
  const restored = useRef(false);
  useEffect(() => {
    if (!restored.current && list.current !== null && rows.length * ROW_HEIGHT > (stored?.scroll ?? 0)) {
      restored.current = true;
      list.current.scrollTop = stored?.scroll ?? 0;
    }
  }, [rows.length, stored]);

  const levelOf = useCallback((key: string) => levels.find((each) => each.key === levelOfKey(key)), [levels]);

  const emit = useCallback((payload: TreeSelectPayload | null) => onSelect?.(payload), [onSelect]);

  // A restored single selection is announced once, so a host's scope sees it.
  const announced = useRef(selectedKey === null);
  useEffect(() => {
    if (announced.current || selection !== 'single' || selectedKey === null) {
      return;
    }
    announced.current = true;
    const level = levelOf(selectedKey);
    const nodeId = idOfKey(selectedKey);
    if (level !== undefined && nodeId !== '') {
      emit({ level: level.key, collection: level.collection, id: nodeId, ids: [nodeId], partial: false });
    }
  }, [selection, selectedKey, levelOf, emit]);

  const selectable = useCallback(
    (key: string) =>
      selection !== 'none' && (selectableLevels === undefined || selectableLevels.includes(levelOfKey(key) ?? '')),
    [selection, selectableLevels],
  );

  const activate = useCallback(
    (row: TreeRow) => {
      if (row.kind === 'more') {
        tree.more(row.parent);
        return;
      }
      if (row.kind === 'error') {
        tree.retry(row.parent);
        return;
      }
      if (row.kind !== 'node') {
        return;
      }
      if (!selectable(row.key)) {
        if (row.hasChildren) tree.setExpanded(row.key, !row.expanded);
        return;
      }
      const level = levelOf(row.key);
      if (selection === 'single') {
        setSelectedKey(row.key);
        emit({
          level: row.node.level,
          collection: level?.collection ?? '',
          id: row.node.id,
          ids: [row.node.id],
          partial: false,
        });
        return;
      }
      const next =
        selection === 'checkbox'
          ? toggleCheck(tree.data, checked, row.key)
          : (() => {
              const set = new Set(checked);
              if (set.has(row.key)) set.delete(row.key);
              else set.add(row.key);
              return { checked: set, partial: false };
            })();
      setChecked(next.checked);
      setSelectedKey(row.key);
      const ids = [...next.checked].map((key) => key.slice(key.indexOf('/') + 1));
      emit({
        level: row.node.level,
        collection: level?.collection ?? '',
        id: row.node.id,
        ids,
        partial: selection === 'checkbox' ? partialOf(tree.data, next.checked) : false,
      });
    },
    [tree, selectable, levelOf, selection, emit, checked],
  );

  const focusIndex = useCallback(
    (index: number) => {
      const bounded = Math.max(0, Math.min(rows.length - 1, index));
      setFocus(bounded);
      const element = list.current;
      if (element !== null) {
        const top = bounded * ROW_HEIGHT;
        if (top < element.scrollTop) element.scrollTop = top;
        else if (top + ROW_HEIGHT > element.scrollTop + element.clientHeight)
          element.scrollTop = top + ROW_HEIGHT - element.clientHeight;
      }
      // R17: a focused node's children are read ahead.
      const row = rows[bounded];
      if (row?.kind === 'node' && row.hasChildren && !tree.data.children.has(row.key) && !tree.searching) {
        tree.prefetch(row.key);
      }
    },
    [rows, tree],
  );

  const onKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
    const effect = keyEffect(rows, focus, event.key);
    if (effect.type === 'none') {
      if (event.key.length === 1 && !event.ctrlKey && !event.metaKey && !event.altKey) {
        const now = Date.now();
        typed.current = {
          text: now - typed.current.at < TYPE_AHEAD_MS ? typed.current.text + event.key : event.key,
          at: now,
        };
        const found = typeAhead(rows, focus, typed.current.text);
        if (found >= 0) {
          event.preventDefault();
          focusIndex(found);
        }
      }
      return;
    }
    event.preventDefault();
    switch (effect.type) {
      case 'focus':
        focusIndex(effect.index);
        break;
      case 'expand':
        tree.setExpanded(effect.key, true);
        break;
      case 'collapse':
        tree.setExpanded(effect.key, false);
        break;
      case 'expandSiblings':
        tree.expandAll(effect.keys);
        break;
      case 'activate': {
        const row = rows[effect.index];
        if (row !== undefined) activate(row);
        break;
      }
    }
  };

  const span = rowWindow(rows.length, scrollTop, height, ROW_HEIGHT, OVERSCAN);
  const focusedRow = rows[Math.min(focus, rows.length - 1)];
  const rowId = (index: number) => `${id}-row-${index}`;

  const canMove = useCallback(
    (key: string) => {
      const level = levelOf(key);
      if (!reparent || level === undefined || tree.searching) return false;
      const field = level.recursive ?? level.parent?.field;
      return (
        field !== undefined &&
        objectPermission(permissions, level.collection).canEdit &&
        fieldVisibility(permissions, level.collection, field) === 'VISIBLE'
      );
    },
    [reparent, levelOf, permissions, tree.searching],
  );
  const canDrop = (key: string, target: string) =>
    key !== target && moveField(levels, key, target) !== null && !loadedDescendants(tree.data, key).includes(target);

  const move = async (key: string, target: string) => {
    setMoveError(null);
    const failure = await tree.move(key, target);
    if (failure !== null) {
      setMoveError(
        failure.code === 'HIERARCHY_CYCLE' ? t('blocks.tree.cycle') : (failure.detail ?? t('blocks.tree.moveError')),
      );
    } else {
      tree.setExpanded(target, true);
    }
  };

  const path = selectedKey === null ? [] : [...pathOf(tree.data, selectedKey), selectedKey];

  return (
    <section className="flex min-w-0 flex-col gap-2" data-testid={testId} aria-label={label}>
      {[...new Set(levels.map((level) => level.collection))].map((collection) => (
        <LevelWatch key={collection} collection={collection} name={hierarchy} onChange={tree.changed} />
      ))}
      {(search || presets.length > 0) && (
        <div className="flex flex-wrap items-end gap-2">
          {search && (
            <SearchBox
              label={t('blocks.tree.search', { tree: label })}
              onSearch={setTerm}
              testId={`${testId}-search`}
            />
          )}
          {presets.length > 0 && (
            <Select
              aria-label={t('blocks.tree.preset')}
              options={[
                { value: '', label: t('blocks.tree.all') },
                ...presets.map((each) => ({ value: each.key, label: each.label })),
              ]}
              value={presetKey}
              onValueChange={setPresetKey}
              testId={`${testId}-preset`}
            />
          )}
        </div>
      )}
      {breadcrumbs && path.length > 0 && (
        <nav aria-label={t('blocks.tree.path')} data-testid={`${testId}-breadcrumbs`}>
          <ol className="flex flex-wrap items-center gap-1 text-sm">
            {path.map((key, index) => {
              const node = tree.data.nodes.get(key);
              return (
                <li key={key} className="flex items-center gap-1">
                  {index > 0 && <Icon name="chevron-right" className="size-3 text-fg-muted" />}
                  {index === path.length - 1 ? (
                    <span aria-current="location">{node?.label ?? key}</span>
                  ) : (
                    <button
                      type="button"
                      className="underline"
                      data-testid={`${testId}-crumb-${index}`}
                      onClick={() => {
                        const row = rows.find((each) => each.key === key);
                        if (row !== undefined) activate(row);
                      }}
                    >
                      {node?.label ?? key}
                    </button>
                  )}
                </li>
              );
            })}
          </ol>
        </nav>
      )}
      {tree.truncated && (
        <p role="status" className="text-sm text-fg-muted" data-testid={`${testId}-truncated`}>
          {t('blocks.tree.truncated', { count: searchLimit })}
        </p>
      )}
      {moveError !== null && (
        <p role="alert" className="text-sm text-danger" data-testid={`${testId}-move-error`}>
          {moveError}
        </p>
      )}
      {reparent && focusedRow?.kind === 'node' && canMove(focusedRow.key) && (
        <div>
          <Button size="sm" variant="secondary" onClick={() => setMoving(focusedRow.key)} testId={`${testId}-move`}>
            {t('blocks.tree.moveTo', { label: focusedRow.node.label })}
          </Button>
        </div>
      )}
      {tree.rootFailed || tree.searchFailed ? (
        <ErrorMessage
          title={t('blocks.tree.loadError')}
          onRetry={() => tree.retry(ROOT)}
          retryLabel={t('blocks.tree.retry')}
          testId={`${testId}-error`}
        />
      ) : tree.searching && !tree.searchPending && rows.every((row) => row.kind !== 'node') ? (
        <p data-testid={`${testId}-no-matches`}>{t('blocks.tree.noMatches')}</p>
      ) : !tree.searching && tree.data.children.get(ROOT)?.loading === false && rows.length === 0 ? (
        <p data-testid={`${testId}-empty`}>{t('blocks.tree.empty')}</p>
      ) : (
        <div
          ref={list}
          role="tree"
          aria-label={label}
          aria-multiselectable={selection === 'multi' || selection === 'checkbox' ? true : undefined}
          aria-activedescendant={focusedRow === undefined ? undefined : rowId(Math.min(focus, rows.length - 1))}
          aria-busy={tree.searchPending || undefined}
          tabIndex={0}
          onKeyDown={onKeyDown}
          onScroll={(event) => setScrollTop(event.currentTarget.scrollTop)}
          className="relative overflow-auto rounded-md border border-border focus-visible:outline-2 focus-visible:outline-ring"
          style={{ height }}
          data-testid={`${testId}-rows`}
        >
          <div className="relative" style={{ height: rows.length * ROW_HEIGHT }}>
            {rows.slice(span.start, span.end).map((row, offset) => {
              const index = span.start + offset;
              return (
                <TreeRowView
                  key={row.key}
                  row={drawn(row)}
                  index={index}
                  id={rowId(index)}
                  testId={testId}
                  focused={index === focus}
                  selection={selection}
                  selected={
                    row.kind === 'node' && (selection === 'single' ? selectedKey === row.key : checked.has(row.key))
                  }
                  check={
                    row.kind === 'node' && selection === 'checkbox' ? checkState(tree.data, checked, row.key) : null
                  }
                  draggable={row.kind === 'node' && canMove(row.key)}
                  dropTarget={dragging !== null && row.kind === 'node' && canDrop(dragging, row.key)}
                  onToggle={() => row.kind === 'node' && tree.setExpanded(row.key, !row.expanded)}
                  onActivate={() => {
                    setFocus(index);
                    activate(row);
                  }}
                  onDragStart={() => setDragging(row.key)}
                  onDragEnd={() => setDragging(null)}
                  onDrop={() => {
                    if (dragging !== null && row.kind === 'node' && canDrop(dragging, row.key)) {
                      void move(dragging, row.key);
                    }
                    setDragging(null);
                  }}
                />
              );
            })}
          </div>
        </div>
      )}
      {moving !== null && (
        <MoveDialog
          hierarchy={hierarchy}
          node={moving}
          label={tree.data.nodes.get(moving)?.label ?? moving}
          targets={levels
            .filter((level) => moveField(levels, moving, `${level.key}/_`) !== null)
            .map((level) => level.key)}
          onClose={() => setMoving(null)}
          onMove={(target) => {
            const key = moving;
            setMoving(null);
            void move(key, target);
          }}
          testId={`${testId}-move-dialog`}
        />
      )}
    </section>
  );
}

/** What a row draws: a `tree/model.ts` row's, or a core model row's (`kn.tree.v1` `rows`). */
interface DrawnRow {
  readonly key: string;
  readonly kind: 'node' | 'more' | 'loading' | 'error';
  readonly depth: number;
  readonly label?: string | undefined;
  readonly badge?: string | null | undefined;
  readonly expanded?: boolean | undefined;
  readonly hasChildren?: boolean | undefined;
  readonly loading?: boolean | undefined;
  readonly setsize?: number | undefined;
  readonly posinset?: number | undefined;
}

function drawn(row: TreeRow): DrawnRow {
  return row.kind === 'node'
    ? {
        key: row.key,
        kind: row.kind,
        depth: row.depth,
        label: row.node.label,
        badge: row.node.badge,
        expanded: row.expanded,
        hasChildren: row.hasChildren,
        loading: row.loading,
        setsize: row.setsize,
        posinset: row.posinset,
      }
    : { key: row.key, kind: row.kind, depth: row.depth };
}

interface TreeRowViewProps {
  readonly row: DrawnRow;
  readonly rowHeight?: number | undefined;
  readonly index: number;
  readonly id: string;
  readonly testId: string;
  readonly focused: boolean;
  readonly selection: TreeSelection;
  readonly selected: boolean;
  readonly check: 'checked' | 'unchecked' | 'mixed' | null;
  readonly draggable: boolean;
  readonly dropTarget: boolean;
  onToggle(): void;
  onActivate(): void;
  onDragStart(): void;
  onDragEnd(): void;
  onDrop(): void;
}

function TreeRowView({
  row,
  rowHeight = ROW_HEIGHT,
  index,
  id,
  testId,
  focused,
  selection,
  selected,
  check,
  draggable,
  dropTarget,
  onToggle,
  onActivate,
  onDragStart,
  onDragEnd,
  onDrop,
}: TreeRowViewProps): ReactNode {
  const t = useT();
  const position = { top: index * rowHeight, height: rowHeight, paddingInlineStart: (row.depth - 1) * INDENT + 4 };
  const base = 'absolute inset-x-0 flex items-center gap-1 px-1 text-sm';
  if (row.kind !== 'node') {
    return (
      // biome-ignore lint/a11y/useFocusableInteractive: focus stays on the tree, which names the row by aria-activedescendant (R19)
      // biome-ignore lint/a11y/useKeyWithClickEvents: the tree handles every key for its rows
      <div
        id={id}
        role="treeitem"
        aria-level={row.depth}
        aria-selected={false}
        className={`${base} text-fg-muted ${focused ? 'bg-accent' : ''}`}
        style={position}
        onClick={onActivate}
        data-testid={`${testId}-${row.kind}`}
      >
        <span className="w-5" />
        {row.kind === 'more'
          ? t('blocks.tree.more')
          : row.kind === 'error'
            ? t('blocks.tree.levelError')
            : t('blocks.tree.loading')}
      </div>
    );
  }
  const drop = {
    onDragOver: (event: DragEvent) => {
      if (dropTarget) event.preventDefault();
    },
    onDrop: (event: DragEvent) => {
      event.preventDefault();
      onDrop();
    },
  };
  return (
    // biome-ignore lint/a11y/useFocusableInteractive: focus stays on the tree, which names the row by aria-activedescendant (R19)
    // biome-ignore lint/a11y/useKeyWithClickEvents: the tree handles every key for its rows
    <div
      id={id}
      role="treeitem"
      aria-level={row.depth}
      aria-setsize={row.setsize}
      aria-posinset={row.posinset}
      aria-expanded={row.hasChildren ? row.expanded : undefined}
      aria-selected={selection === 'none' || selection === 'checkbox' ? undefined : selected}
      aria-checked={check === null ? undefined : check === 'mixed' ? 'mixed' : check === 'checked'}
      aria-busy={row.loading || undefined}
      className={`${base} cursor-default ${selected ? 'bg-accent font-semibold' : 'hover:bg-accent'} ${focused ? 'outline outline-2 -outline-offset-2 outline-ring' : ''} ${dropTarget ? 'ring-1 ring-primary' : ''}`}
      style={position}
      draggable={draggable}
      onDragStart={(event) => {
        event.dataTransfer.effectAllowed = 'move';
        event.dataTransfer.setData('text/plain', row.key);
        onDragStart();
      }}
      onDragEnd={onDragEnd}
      {...drop}
      onClick={onActivate}
      data-testid={`${testId}-node-${row.key}`}
      data-key={row.key}
    >
      {row.hasChildren ? (
        <button
          type="button"
          tabIndex={-1}
          aria-hidden
          className="flex size-5 items-center justify-center"
          onClick={(event) => {
            event.stopPropagation();
            onToggle();
          }}
          data-testid={`${testId}-toggle-${row.key}`}
        >
          <Icon name={row.expanded ? 'chevron-down' : 'chevron-right'} className="size-4" />
        </button>
      ) : (
        <span className="w-5" />
      )}
      {check !== null && (
        <Checkbox
          tabIndex={-1}
          aria-hidden
          checked={check === 'mixed' ? 'indeterminate' : check === 'checked'}
          onClick={(event) => {
            event.stopPropagation();
            onActivate();
          }}
        />
      )}
      <span className="truncate">{row.label}</span>
      {row.badge !== undefined && row.badge !== null && (
        <span className="rounded bg-muted px-1 text-xs text-fg-muted">{row.badge}</span>
      )}
      {row.loading && <Icon name="loader-circle" className="size-3 animate-spin text-fg-muted" />}
    </div>
  );
}

function MoveDialog({
  hierarchy,
  node,
  label,
  targets,
  onClose,
  onMove,
  testId,
}: {
  hierarchy: string;
  node: string;
  label: string;
  targets: readonly string[];
  onClose(): void;
  onMove(target: string): void;
  testId: string;
}): ReactNode {
  const t = useT();
  const [target, setTarget] = useState<string | null>(null);
  const hidden = useMemo(() => new Set([node]), [node]);
  return (
    <Dialog
      open
      onOpenChange={(open) => !open && onClose()}
      title={t('blocks.tree.moveTitle', { label })}
      testId={testId}
      footer={
        <>
          <Button variant="secondary" onClick={onClose} testId={`${testId}-cancel`}>
            {t('blocks.tree.cancel')}
          </Button>
          <Button
            disabled={target === null}
            onClick={() => target !== null && onMove(target)}
            testId={`${testId}-confirm`}
          >
            {t('blocks.tree.move')}
          </Button>
        </>
      }
    >
      <Tree
        hierarchy={hierarchy}
        selection="single"
        persistKey=""
        hidden={hidden}
        selectableLevels={targets}
        height={320}
        onSelect={(payload) => setTarget(payload === null ? null : `${payload.level}/${payload.id}`)}
        testId={`${testId}-tree`}
      />
    </Dialog>
  );
}

type ReadyTree = Required<RenderModelTree>;
type ModelRow = ReadyTree['rows'][number];

/** The keys the tree pattern takes; a printable character is type-ahead (R19). */
const TREE_KEYS = new Set(['ArrowUp', 'ArrowDown', 'ArrowLeft', 'ArrowRight', 'Home', 'End', 'Enter', ' ', '*']);

/**
 * `kn.tree` in a view: draws `render-models/kn.tree.v1` and sends `key {key}`, `toggle {key}`,
 * `activate {key}`, `scroll {top}`, `search {term}`, `preset {key}`, `move {key, target}` and
 * `$retry`. The core's `scrollTop` moves the list only when the core moved it (focus by key, a
 * restored state), never back over the user's own scroll.
 */
export function TreeNode({
  testId: nodeTestId,
  props,
  model,
  dispatch,
}: ViewComponentProps<RenderModelTree>): ReactNode {
  const t = useT();
  const testId = `${nodeTestId}-tree`;
  const id = useId();
  const list = useRef<HTMLDivElement>(null);
  // The last scroll this list reported: the core's echo of it is not a move of its own.
  const reported = useRef<number | null>(null);
  const [dragging, setDragging] = useState<ModelRow | null>(null);
  const [moving, setMoving] = useState<ModelRow | null>(null);
  const hierarchy = typeof props.hierarchy === 'string' ? props.hierarchy : '';
  const height = typeof props.height === 'number' ? props.height : DEFAULT_HEIGHT;
  const searchLimit = typeof props.searchLimit === 'number' ? props.searchLimit : DEFAULT_PAGE;
  const breadcrumbs = props.breadcrumbs === true;
  const scrollTop = model?.scrollTop ?? 0;
  const count = model?.count ?? 0;
  const rowHeight = model?.rowHeight ?? ROW_HEIGHT;

  useEffect(() => {
    const element = list.current;
    if (element === null || count * rowHeight < scrollTop) {
      return;
    }
    if (reported.current !== null && Math.abs(reported.current - scrollTop) < 1) {
      return;
    }
    reported.current = null;
    if (Math.abs(element.scrollTop - scrollTop) >= 1) {
      element.scrollTop = scrollTop;
    }
  }, [scrollTop, count, rowHeight]);

  if (model === undefined || model.data === 'pending') {
    return <Skeleton className="h-8 w-full" data-testid={`${testId}-loading`} />;
  }
  if (model.data === 'missing') {
    return (
      <p role="alert" data-testid={`${testId}-missing`}>
        {t('blocks.tree.missing', { name: hierarchy })}
      </p>
    );
  }
  if (model.data === 'error') {
    return (
      <ErrorMessage
        title={t('blocks.tree.loadError')}
        onRetry={() => dispatch('$retry')}
        retryLabel={t('blocks.tree.retry')}
        testId={`${testId}-error`}
      />
    );
  }
  const ready = model as ReadyTree;
  const { rows, search, label } = ready;
  const searching = search !== null;
  const searchPending = search?.status === 'pending';
  const focused = rows.find((row) => row.focused);
  const rowId = (index: number) => `${id}-row-${index}`;
  const canDrop = (from: ModelRow, to: ModelRow) =>
    from.key !== to.key && to.kind === 'node' && (from.moveLevels ?? []).includes(to.level ?? '');
  const moveError = ready.moveError;

  const onKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
    const printable = event.key.length === 1 && !event.ctrlKey && !event.metaKey && !event.altKey;
    if (!TREE_KEYS.has(event.key) && !printable) {
      return;
    }
    if (TREE_KEYS.has(event.key)) {
      event.preventDefault();
    }
    dispatch('key', { key: event.key });
  };

  return (
    <section className="flex min-w-0 flex-col gap-2" data-testid={testId} aria-label={label}>
      {(ready.searchable || ready.presets.length > 0) && (
        <div className="flex flex-wrap items-end gap-2">
          {ready.searchable && (
            <SearchBox
              label={t('blocks.tree.search', { tree: label })}
              onSearch={(term) => dispatch('search', { term })}
              testId={`${testId}-search`}
            />
          )}
          {ready.presets.length > 0 && (
            <Select
              aria-label={t('blocks.tree.preset')}
              options={[
                { value: '', label: t('blocks.tree.all') },
                ...ready.presets.map((each) => ({ value: each.key, label: each.label })),
              ]}
              value={ready.presets.find((each) => each.chosen)?.key ?? ''}
              onValueChange={(value) => dispatch('preset', { key: value === '' ? null : value })}
              testId={`${testId}-preset`}
            />
          )}
        </div>
      )}
      {breadcrumbs && ready.path.length > 0 && (
        <nav aria-label={t('blocks.tree.path')} data-testid={`${testId}-breadcrumbs`}>
          <ol className="flex flex-wrap items-center gap-1 text-sm">
            {ready.path.map((crumb, index) => (
              <li key={crumb.key} className="flex items-center gap-1">
                {index > 0 && <Icon name="chevron-right" className="size-3 text-fg-muted" />}
                {index === ready.path.length - 1 ? (
                  <span aria-current="location">{crumb.label}</span>
                ) : (
                  <button
                    type="button"
                    className="underline"
                    data-testid={`${testId}-crumb-${index}`}
                    onClick={() => dispatch('activate', { key: crumb.key })}
                  >
                    {crumb.label}
                  </button>
                )}
              </li>
            ))}
          </ol>
        </nav>
      )}
      {search?.truncated === true && (
        <p role="status" className="text-sm text-fg-muted" data-testid={`${testId}-truncated`}>
          {t('blocks.tree.truncated', { count: searchLimit })}
        </p>
      )}
      {moveError !== null && (
        <p role="alert" className="text-sm text-danger" data-testid={`${testId}-move-error`}>
          {moveError.code === 'HIERARCHY_CYCLE'
            ? t('blocks.tree.cycle')
            : moveError.text === ''
              ? t('blocks.tree.moveError')
              : moveError.text}
        </p>
      )}
      {ready.reparent && focused?.kind === 'node' && focused.movable === true && (
        <div>
          <Button size="sm" variant="secondary" onClick={() => setMoving(focused)} testId={`${testId}-move`}>
            {t('blocks.tree.moveTo', { label: focused.label ?? focused.key })}
          </Button>
        </div>
      )}
      {search?.status === 'error' ? (
        <ErrorMessage
          title={t('blocks.tree.loadError')}
          onRetry={() => dispatch('$retry')}
          retryLabel={t('blocks.tree.retry')}
          testId={`${testId}-error`}
        />
      ) : searching && !searchPending && rows.every((row) => row.kind !== 'node') ? (
        <p data-testid={`${testId}-no-matches`}>{t('blocks.tree.noMatches')}</p>
      ) : !searching && ready.count === 0 ? (
        <p data-testid={`${testId}-empty`}>{t('blocks.tree.empty')}</p>
      ) : (
        <div
          ref={list}
          role="tree"
          aria-label={label}
          aria-multiselectable={ready.selection === 'multi' || ready.selection === 'checkbox' ? true : undefined}
          aria-activedescendant={focused === undefined ? undefined : rowId(focused.index)}
          aria-busy={searchPending || undefined}
          tabIndex={0}
          onKeyDown={onKeyDown}
          onScroll={(event) => {
            const top = event.currentTarget.scrollTop;
            reported.current = top;
            dispatch('scroll', { top });
          }}
          className="relative overflow-auto rounded-md border border-border focus-visible:outline-2 focus-visible:outline-ring"
          style={{ height }}
          data-testid={`${testId}-rows`}
        >
          <div className="relative" style={{ height: ready.count * rowHeight }}>
            {rows.map((row) => (
              <TreeRowView
                key={row.key}
                row={row}
                rowHeight={rowHeight}
                index={row.index}
                id={rowId(row.index)}
                testId={testId}
                focused={row.focused}
                selection={ready.selection}
                selected={row.kind === 'node' && row.selected === true}
                check={row.check ?? null}
                draggable={row.movable === true}
                dropTarget={dragging !== null && canDrop(dragging, row)}
                onToggle={() => dispatch('toggle', { key: row.key })}
                onActivate={() => dispatch('activate', { key: row.key })}
                onDragStart={() => setDragging(row)}
                onDragEnd={() => setDragging(null)}
                onDrop={() => {
                  if (dragging !== null && canDrop(dragging, row)) {
                    dispatch('move', { key: dragging.key, target: row.key });
                  }
                  setDragging(null);
                }}
              />
            ))}
          </div>
        </div>
      )}
      {moving !== null && (
        <MoveDialog
          hierarchy={hierarchy}
          node={moving.key}
          label={moving.label ?? moving.key}
          targets={moving.moveLevels ?? []}
          onClose={() => setMoving(null)}
          onMove={(target) => {
            const key = moving.key;
            setMoving(null);
            dispatch('move', { key, target });
          }}
          testId={`${testId}-move-dialog`}
        />
      )}
    </section>
  );
}
