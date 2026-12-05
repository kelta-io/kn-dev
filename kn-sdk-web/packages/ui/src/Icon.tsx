import {
  ArrowDown,
  ArrowLeft,
  ArrowUp,
  ArrowUpDown,
  Bold,
  Box,
  Building,
  Calendar,
  Check,
  ChevronDown,
  ChevronLeft,
  ChevronRight,
  Circle,
  CircleAlert,
  Clock,
  Copy,
  Database,
  Ellipsis,
  ExternalLink,
  File,
  Folder,
  Globe,
  House,
  Info,
  Italic,
  KeyRound,
  Layers,
  LayoutGrid,
  Link,
  List,
  ListOrdered,
  LoaderCircle,
  Lock,
  LogOut,
  type LucideIcon,
  Mail,
  MapPin,
  Menu,
  Monitor,
  Moon,
  Pencil,
  Pin,
  Plus,
  RefreshCw,
  Search,
  Settings,
  Shield,
  Square,
  Star,
  Sun,
  Table,
  Trash,
  TriangleAlert,
  Underline,
  User,
  Users,
  Wrench,
  X,
} from 'lucide-react';
import { type ReactNode, useEffect, useState } from 'react';
import { cn } from './cn.ts';

/**
 * The chrome set (spec p8/14 R7): the names the shell and the blocks draw on every page stay static
 * imports, keyed by their Lucide names. Every other name of the icon set
 * (`kn-protocol/ui/icons/icon-set.json`: all of Lucide, its aliases and the flags) loads its own
 * module on first use.
 */
const CHROME: Readonly<Record<string, LucideIcon>> = {
  'arrow-down': ArrowDown,
  'arrow-left': ArrowLeft,
  'arrow-up': ArrowUp,
  'arrow-up-down': ArrowUpDown,
  bold: Bold,
  box: Box,
  building: Building,
  calendar: Calendar,
  check: Check,
  'chevron-down': ChevronDown,
  'chevron-left': ChevronLeft,
  'chevron-right': ChevronRight,
  circle: Circle,
  'circle-alert': CircleAlert,
  clock: Clock,
  copy: Copy,
  database: Database,
  ellipsis: Ellipsis,
  'external-link': ExternalLink,
  file: File,
  folder: Folder,
  globe: Globe,
  home: House,
  house: House,
  info: Info,
  italic: Italic,
  'key-round': KeyRound,
  layers: Layers,
  'layout-grid': LayoutGrid,
  link: Link,
  list: List,
  'list-ordered': ListOrdered,
  'loader-circle': LoaderCircle,
  lock: Lock,
  'log-out': LogOut,
  mail: Mail,
  'map-pin': MapPin,
  menu: Menu,
  monitor: Monitor,
  moon: Moon,
  pencil: Pencil,
  pin: Pin,
  plus: Plus,
  'refresh-cw': RefreshCw,
  search: Search,
  settings: Settings,
  shield: Shield,
  square: Square,
  star: Star,
  sun: Sun,
  table: Table,
  trash: Trash,
  'triangle-alert': TriangleAlert,
  underline: Underline,
  user: User,
  users: Users,
  wrench: Wrench,
  x: X,
};

export const DEFAULT_ICON = 'square';
/** The chrome set's names, drawn without a network fetch. */
export const CHROME_ICON_NAMES: readonly string[] = Object.keys(CHROME).sort();
/** R3's grammar: a Lucide name or `flag:<ISO 3166-1 alpha-2 code>`. */
export const ICON_NAME_PATTERN = /^(?:[a-z0-9]+(?:-[a-z0-9]+)*|flag:[a-z]{2})$/;
const FLAG = /^flag:([a-z]{2})$/;

/** A chrome name, drawn at once. */
export function hasChromeIcon(name: string): boolean {
  return Object.hasOwn(CHROME, name);
}

type Loaded = LucideIcon | null;
type Imports = Readonly<Record<string, () => Promise<{ default: LucideIcon }>>>;

const loaded = new Map<string, Loaded>();
const pending = new Map<string, Promise<Loaded>>();
let importsPromise: Promise<Imports> | undefined;

/**
 * Lucide's per-icon dynamic imports (names and aliases). The map itself is a lazy chunk too, so
 * neither it nor any icon module lands in the shell's entry chunk (R7, kn-shell's budget B5).
 */
function imports(): Promise<Imports> {
  importsPromise ??= import('lucide-react/dynamicIconImports').then((module) => module.default as unknown as Imports);
  return importsPromise;
}

/** Load a set name's module (an alias loads its target); `null` when the set has no such name. */
export function loadIcon(name: string): Promise<Loaded> {
  if (hasChromeIcon(name)) return Promise.resolve(CHROME[name] ?? null);
  const done = loaded.get(name);
  if (done !== undefined) return Promise.resolve(done);
  let load = pending.get(name);
  if (load === undefined) {
    load = imports()
      .then((map) => (Object.hasOwn(map, name) ? map[name]?.().then((module) => module.default) : undefined))
      .then(
        (component) => component ?? null,
        () => null,
      )
      .then((component) => {
        loaded.set(name, component);
        pending.delete(name);
        return component;
      });
    pending.set(name, load);
  }
  return load;
}

/** The component a name draws now: chrome or already loaded; `undefined` while it still loads. */
function resolved(name: string | null | undefined): Loaded | undefined {
  if (name === null || name === undefined || name === '' || !ICON_NAME_PATTERN.test(name)) return null;
  if (hasChromeIcon(name)) return CHROME[name] ?? null;
  return loaded.get(name);
}

export interface IconProps {
  /** A name of the icon set; an unknown name renders the default icon (p1/11's safety net, R6). */
  readonly name: string | null | undefined;
  /** An accessible name; without one the icon is decorative (`aria-hidden`). */
  readonly label?: string;
  readonly className?: string;
  readonly testId?: string | undefined;
}

/**
 * Keyboard: not focusable. ARIA: `aria-hidden` without `label`, else `role="img"` with it (a flag's
 * `alt`). Every drawn icon carries `data-icon`, the name as given (spec p8/14 R7). A name still
 * loading holds a same-size empty box, so rows do not shift. `flag:<code>` is kn-shell's own
 * `/flags/<code>.svg` (4:3), so `img-src 'self'` covers it.
 */
export function Icon({ name, label, className, testId }: IconProps): ReactNode {
  const flag = name === null || name === undefined ? null : FLAG.exec(name);
  const [, rerender] = useState(0);
  const current = flag === null ? resolved(name) : null;
  useEffect(() => {
    if (flag !== null || current !== undefined || typeof name !== 'string') return;
    let live = true;
    void loadIcon(name).then(() => {
      if (live) rerender((n) => n + 1);
    });
    return () => {
      live = false;
    };
  }, [name, flag, current]);
  const aria = label === undefined ? { 'aria-hidden': true } : { role: 'img', 'aria-label': label };
  if (flag !== null) {
    return (
      <FlagImage code={flag[1] ?? ''} name={name ?? ''} label={label} className={className} testId={testId} />
    );
  }
  if (current === undefined) {
    return (
      <span
        data-testid={testId}
        data-icon={name ?? undefined}
        data-icon-loading=""
        className={cn('inline-block size-4 shrink-0', className)}
        {...aria}
      />
    );
  }
  const Component = current ?? CHROME[DEFAULT_ICON] ?? Square;
  return (
    <Component
      data-testid={testId}
      data-icon={name ?? undefined}
      className={cn('size-4 shrink-0', className)}
      {...aria}
    />
  );
}

function FlagImage({
  code,
  name,
  label,
  className,
  testId,
}: {
  readonly code: string;
  readonly name: string;
  readonly label: string | undefined;
  readonly className: string | undefined;
  readonly testId: string | undefined;
}): ReactNode {
  const [failed, setFailed] = useState(false);
  if (failed) {
    return (
      <Square
        data-testid={testId}
        data-icon={name}
        className={cn('size-4 shrink-0', className)}
        {...(label === undefined ? { 'aria-hidden': true } : { role: 'img', 'aria-label': label })}
      />
    );
  }
  return (
    <img
      src={`/flags/${code}.svg`}
      alt={label ?? ''}
      {...(label === undefined ? { 'aria-hidden': true } : {})}
      data-testid={testId}
      data-icon={name}
      onError={() => setFailed(true)}
      className={cn('inline-block h-3 w-4 shrink-0 rounded-sm border border-border object-cover', className)}
    />
  );
}
