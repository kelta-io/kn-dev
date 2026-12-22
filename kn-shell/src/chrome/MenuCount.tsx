// A menu link's count badge (kn-dev spec p3/12 C10): the number of rows of one collection that match
// the link's fixed filters, `{"$user": "id"}` replaced by the signed-in user's id. One
// `GET /api/{collection}/_aggregate` through the standard client (its session handling takes a
// `401`); the one group's `count` shows as `nav-count-<key>`, "99+" above 99, nothing at 0. A `403`
// or `404` hides it without a word; another failure hides it and logs once. It asks again on a
// frame of its collection, at most once per `ui.realtime.min-refetch-ms` and only while the document
// is visible; after a `resync` with a random delay; and when the window regains focus. Never on a
// timer. At most `ui.menus.max-counts` badges show across the menus on screen, in menu order, then
// item order (`MenuCountSlots`). A menu behind a closed button (the app chrome's Views) reads its
// links' counts through `MenuCountsProvider`, shows their sum on the button (`MenuCountTotal`) and
// shares each value with the link's badge once it opens: one read per link (Craig, 2026-11-23).
import { isUserToken, type UserToken, withUser } from '@kn/blocks';
import { isApiError, type QueryPair, type UiMenuItems, type UiMenuItemsItem } from '@kn/sdk';
import { useApi } from '@kn/sdk/react';
import {
  createContext,
  type ReactNode,
  type RefObject,
  useCallback,
  useContext,
  useEffect,
  useId,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  useSyncExternalStore,
} from 'react';
import { useCollectionFrames } from '../realtime/provider.tsx';
import { useShell } from '../shell/context.tsx';
import { minRefetchMs, RefetchThrottle } from '../shell/refetch.ts';

const MAX_COUNTS_SETTING = 'ui.menus.max-counts';
const MAX_COUNTS_DEFAULT = 5;

/** `ui.menus.max-counts` when it is an integer from 0 to 20, else its default. */
export function maxMenuCounts(settings: Readonly<Record<string, unknown>>): number {
  const value = settings[MAX_COUNTS_SETTING];
  return typeof value === 'number' && Number.isInteger(value) && value >= 0 && value <= 20 ? value : MAX_COUNTS_DEFAULT;
}

export interface MenuCountFilter {
  readonly field: string;
  /** `eq`, or `isnull` whose `value` is a boolean (spec p8/27 R14). */
  readonly op: 'eq' | 'isnull';
  readonly value: string | number | boolean | UserToken;
}

/** A link's `count` (`ui-menu-items.v1`): one collection, one to three `eq` or `isnull` filters. */
export interface MenuItemCount {
  readonly collection: string;
  readonly filters: readonly MenuCountFilter[];
}

const isObject = (value: unknown): value is Readonly<Record<string, unknown>> =>
  typeof value === 'object' && value !== null && !Array.isArray(value);

function countFilter(value: unknown): MenuCountFilter | null {
  if (!isObject(value) || typeof value.field !== 'string' || value.field === '') {
    return null;
  }
  const operand = value.value;
  if (value.op === 'isnull') {
    return typeof operand === 'boolean' ? { field: value.field, op: 'isnull', value: operand } : null;
  }
  if (value.op !== 'eq') {
    return null;
  }
  if (typeof operand === 'string' || typeof operand === 'number' || typeof operand === 'boolean') {
    return { field: value.field, op: 'eq', value: operand };
  }
  return isUserToken(operand) ? { field: value.field, op: 'eq', value: operand } : null;
}

/**
 * The item's `count`, or null when it has none or one the shell cannot send. The manifest's item
 * type predates the member, so it is read from the row as data.
 */
export function menuCountOf(item: UiMenuItemsItem): MenuItemCount | null {
  const count: unknown = (item as { readonly count?: unknown }).count;
  if (!isObject(count) || typeof count.collection !== 'string' || count.collection === '') {
    return null;
  }
  const raw = count.filters;
  if (!Array.isArray(raw) || raw.length < 1 || raw.length > 3) {
    return null;
  }
  const filters = raw.map(countFilter);
  return filters.every((filter): filter is MenuCountFilter => filter !== null)
    ? { collection: count.collection, filters }
    : null;
}

/** The query of `count` for `userId`; null when it needs a user and there is none (no request at all). */
export function countQuery(count: MenuItemCount, userId: string | null): QueryPair[] | null {
  if (userId === null || userId === '') {
    return null;
  }
  const pairs: QueryPair[] = [];
  for (const filter of count.filters) {
    const value = withUser(filter.value, userId);
    if (value === undefined) {
      return null;
    }
    pairs.push([`filter[${filter.field}][${filter.op}]`, String(value)]);
  }
  return pairs;
}

/** The one group's `count` of an `_aggregate` answer; 0 when there is no group. */
export function groupCount(document: unknown): number {
  const data = isObject(document) ? document.data : undefined;
  const attributes = isObject(data) ? data.attributes : undefined;
  const groups = isObject(attributes) ? attributes.groups : undefined;
  const first: unknown = Array.isArray(groups) ? groups[0] : undefined;
  const count = isObject(first) ? first.count : undefined;
  return typeof count === 'number' && Number.isFinite(count) && count > 0 ? count : 0;
}

/** The badge's text: nothing at 0, "99+" above 99. */
export function countText(count: number): string | null {
  return count <= 0 ? null : count > 99 ? '99+' : String(count);
}

/** The links of `items` that carry a sendable count, in item order (a group's links in place). */
export function countLinks(items: UiMenuItems): { readonly key: string; readonly count: MenuItemCount }[] {
  return items.flatMap((item) => {
    if (item.children !== undefined) {
      return countLinks(item.children);
    }
    const count = menuCountOf(item);
    return count === null ? [] : [{ key: item.key, count }];
  });
}

/** The keys of the links of `items` that carry a sendable count, in item order (a group's links in place). */
export function countKeys(items: UiMenuItems): string[] {
  return countLinks(items).map((link) => link.key);
}

/** The sum of the counts a closed menu holds; the unknown and failed ones add nothing. */
export function countTotal(values: Iterable<number | null>): number {
  let total = 0;
  for (const value of values) {
    total += value !== null && value > 0 ? value : 0;
  }
  return total;
}

interface RegisteredMenu {
  readonly element: Element;
  readonly keys: readonly string[];
}

type Allowed = ReadonlyMap<string, ReadonlySet<string>>;

/**
 * Which links of the menus on screen may show a count: the first `max` count links, menus in
 * document order, then item order. Each mounted menu registers its element and its count links.
 */
export class MenuCountSlots {
  private readonly menus = new Map<string, RegisteredMenu>();
  private readonly listeners = new Set<() => void>();
  private allowed: Allowed = new Map();

  constructor(private max: number) {}

  setMax(max: number): void {
    if (max !== this.max) {
      this.max = max;
      this.recompute();
    }
  }

  register(menu: string, element: Element, keys: readonly string[]): () => void {
    this.menus.set(menu, { element, keys });
    this.recompute();
    return () => {
      if (this.menus.get(menu)?.element === element) {
        this.menus.delete(menu);
        this.recompute();
      }
    };
  }

  readonly subscribe = (listener: () => void): (() => void) => {
    this.listeners.add(listener);
    return () => this.listeners.delete(listener);
  };

  readonly snapshot = (): Allowed => this.allowed;

  private recompute(): void {
    const ordered = [...this.menus.entries()].sort(([, a], [, b]) =>
      a.element === b.element
        ? 0
        : a.element.compareDocumentPosition(b.element) & Node.DOCUMENT_POSITION_FOLLOWING
          ? -1
          : 1,
    );
    let left = this.max;
    const next = new Map<string, ReadonlySet<string>>();
    for (const [menu, { keys }] of ordered) {
      const taken = keys.slice(0, Math.max(0, left));
      left -= taken.length;
      next.set(menu, new Set(taken));
    }
    this.allowed = next;
    for (const listener of [...this.listeners]) {
      listener();
    }
  }
}

export const MenuCountContext = createContext<MenuCountSlots | null>(null);

const NONE: Allowed = new Map();
const noSubscription = (): (() => void) => () => undefined;

/**
 * Registers the menu rendered into `element` with the shell's count slots; answers whether a link
 * may show its count. Outside the shell's root no link shows one.
 */
export function useMenuCountSlots(items: UiMenuItems, element: RefObject<Element | null>): (key: string) => boolean {
  const slots = useContext(MenuCountContext);
  const menu = useId();
  const signature = countKeys(items).join('\n');
  useLayoutEffect(() => {
    if (slots === null || element.current === null || signature === '') {
      return undefined;
    }
    return slots.register(menu, element.current, signature.split('\n'));
  }, [slots, menu, signature, element]);
  const allowed = useSyncExternalStore(slots?.subscribe ?? noSubscription, slots?.snapshot ?? (() => NONE));
  return (key) => allowed.get(menu)?.has(key) === true;
}

/** Statuses that hide the badge without a word: no read of that collection, or no such collection. */
const QUIET = new Set([401, 403, 404]);

/** One link's count, read and followed as the header says; null while unknown, on failure or without a user. */
function useMenuCountValue(itemKey: string, count: MenuItemCount): number | null {
  const client = useApi();
  const { principal, settings } = useShell();
  const query = countQuery(count, principal.userId);
  const signature = query === null ? null : JSON.stringify(query);
  const [value, setValue] = useState<number | null>(null);
  const interval = useRef(minRefetchMs(settings));
  useLayoutEffect(() => {
    interval.current = minRefetchMs(settings);
  }, [settings]);
  const throttle = useRef<RefetchThrottle | null>(null);

  useEffect(() => {
    setValue(null);
    if (signature === null) {
      return undefined;
    }
    const pairs = JSON.parse(signature) as QueryPair[];
    let reader: AbortController | null = null;
    let logged = false;
    const read = (): void => {
      reader?.abort();
      const current = new AbortController();
      reader = current;
      client.get<unknown>(`/api/${count.collection}/_aggregate`, { query: pairs, signal: current.signal }).then(
        (response) => {
          if (!current.signal.aborted) {
            setValue(groupCount(response.data));
          }
        },
        (error: unknown) => {
          if (current.signal.aborted) {
            return;
          }
          setValue(null);
          // A 401 is the client's session handling's; 403 and 404 say the caller has no such count.
          if (isApiError(error) && error.status !== null && QUIET.has(error.status)) {
            return;
          }
          if (!logged) {
            logged = true;
            console.warn(`menu count ${itemKey}: the count of ${count.collection} could not be read`);
          }
        },
      );
    };
    const gate = new RefetchThrottle(read, () => interval.current);
    throttle.current = gate;
    read();
    gate.noteRead();
    const focus = (): void => gate.request();
    const visibility = (): void => gate.visibilityChanged();
    window.addEventListener('focus', focus);
    document.addEventListener('visibilitychange', visibility);
    return () => {
      window.removeEventListener('focus', focus);
      document.removeEventListener('visibilitychange', visibility);
      gate.stop();
      reader?.abort();
      if (throttle.current === gate) {
        throttle.current = null;
      }
    };
  }, [client, count.collection, signature, itemKey]);

  useCollectionFrames(signature === null ? null : count.collection, (frames) => {
    if (frames.kind === 'stale') {
      throttle.current?.requestJittered();
    } else {
      throttle.current?.request();
    }
  });

  return value;
}

function CountBadge({ testId, value }: { readonly testId: string; readonly value: number | null }): ReactNode {
  const text = value === null ? null : countText(value);
  return text === null ? null : (
    <span
      data-testid={testId}
      className="ml-1 inline-flex min-w-5 shrink-0 items-center justify-center rounded-full bg-primary px-1.5 font-medium text-primary-fg text-xs leading-5"
    >
      {text}
    </span>
  );
}

/** The counts a `MenuCountsProvider` reads, by link key. */
const MenuCountValues = createContext<ReadonlyMap<string, number | null> | null>(null);

function ReadMenuCount({ itemKey, count }: { readonly itemKey: string; readonly count: MenuItemCount }): ReactNode {
  return <CountBadge testId={`nav-count-${itemKey}`} value={useMenuCountValue(itemKey, count)} />;
}

/**
 * The badge of one link: shows nothing at 0 or on failure. Under a `MenuCountsProvider` that reads
 * this link it shows the provider's value; else it reads and follows its own count.
 */
export function MenuCount({ itemKey, count }: { readonly itemKey: string; readonly count: MenuItemCount }): ReactNode {
  const shared = useContext(MenuCountValues);
  return shared?.has(itemKey) === true ? (
    <CountBadge testId={`nav-count-${itemKey}`} value={shared.get(itemKey) ?? null} />
  ) : (
    <ReadMenuCount itemKey={itemKey} count={count} />
  );
}

function CountReader({
  itemKey,
  count,
  report,
}: {
  readonly itemKey: string;
  readonly count: MenuItemCount;
  readonly report: (key: string, value: number | null) => void;
}): ReactNode {
  const value = useMenuCountValue(itemKey, count);
  useEffect(() => report(itemKey, value), [report, itemKey, value]);
  return null;
}

/**
 * Reads the counts of a menu that sits behind a closed button: its first `ui.menus.max-counts`
 * count links in item order, the ones its `MenuItems` shows once open. Each is read and followed
 * once, here, while the chrome is mounted; the links' badges inside and `MenuCountTotal` show them.
 */
export function MenuCountsProvider({
  items,
  children,
}: {
  readonly items: UiMenuItems;
  readonly children: ReactNode;
}): ReactNode {
  const { settings } = useShell();
  const max = maxMenuCounts(settings);
  const links = useMemo(() => countLinks(items).slice(0, max), [items, max]);
  const [values, setValues] = useState<ReadonlyMap<string, number | null>>(() => new Map());
  const report = useCallback((key: string, value: number | null) => {
    setValues((previous) =>
      previous.has(key) && previous.get(key) === value ? previous : new Map(previous).set(key, value),
    );
  }, []);
  const shared = useMemo(
    () => new Map(links.map((link) => [link.key, values.get(link.key) ?? null] as const)),
    [links, values],
  );
  return (
    <MenuCountValues.Provider value={shared}>
      {links.map((link) => (
        <CountReader key={link.key} itemKey={link.key} count={link.count} report={report} />
      ))}
      {children}
    </MenuCountValues.Provider>
  );
}

/** A closed menu's badge: the sum of the counts its `MenuCountsProvider` reads ("99+" above 99, nothing at 0). */
export function MenuCountTotal({ testId }: { readonly testId: string }): ReactNode {
  const shared = useContext(MenuCountValues);
  return <CountBadge testId={testId} value={countTotal(shared?.values() ?? [])} />;
}
