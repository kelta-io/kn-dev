import {
  ArrowDown,
  ArrowLeft,
  ArrowUp,
  ArrowUpDown,
  Bell,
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
  Inbox,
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
import type { Tone } from './tokens.ts';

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
  bell: Bell,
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
  inbox: Inbox,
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

/** A drawn icon's box: 12, 16 (the default) or 24 px. */
export type IconSize = 'sm' | 'md' | 'lg';

const SIZES: Readonly<Record<IconSize, string>> = { sm: 'size-3', md: 'size-4', lg: 'size-6' };
/** A flag keeps its 4:3 box at each size. */
const FLAG_SIZES: Readonly<Record<IconSize, string>> = { sm: 'h-2.25 w-3', md: 'h-3 w-4', lg: 'h-4.5 w-6' };

/** A tone's color for the icon itself: the tone's text color, never a tint (ops/ui-ledger R4). */
const TONE_COLORS: Readonly<Record<Tone, string>> = {
  success: 'text-success',
  info: 'text-info',
  warning: 'text-warning',
  danger: 'text-danger',
  neutral: 'text-muted-fg',
};

export interface IconProps {
  /** A name of the icon set; an unknown name renders the default icon (p1/11's safety net, R6). */
  readonly name: string | null | undefined;
  /** An accessible name; without one the icon is decorative (`aria-hidden`). */
  readonly label?: string;
  /** One of Ledger's five tones; without one the icon takes the text's color. */
  readonly tone?: Tone | undefined;
  /** Default `md`, 16 px; a `className` size still wins. */
  readonly size?: IconSize | undefined;
  readonly className?: string;
  readonly testId?: string | undefined;
}

/**
 * Keyboard: not focusable. ARIA: `aria-hidden` without `label`, else `role="img"` with it (a flag's
 * `alt`). Every drawn icon carries `data-icon`, the name as given (spec p8/14 R7). A name still
 * loading holds a same-size empty box, so rows do not shift. `flag:<code>` is kn-shell's own
 * `/ui/shell/flags/<code>.svg` (4:3; not `/flags/`, which a workspace slug could be), so `img-src 'self'` covers it.
 */
export function Icon({ name, label, tone, size = 'md', className: given, testId }: IconProps): ReactNode {
  const className = cn('shrink-0', SIZES[size], tone === undefined ? undefined : TONE_COLORS[tone], given);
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
      <FlagImage
        code={flag[1] ?? ''}
        name={name ?? ''}
        label={label}
        boxClassName={className}
        className={cn(FLAG_SIZES[size], given)}
        testId={testId}
      />
    );
  }
  if (current === undefined) {
    return (
      <span
        data-testid={testId}
        data-icon={name ?? undefined}
        data-icon-loading=""
        className={cn('inline-block', className)}
        {...aria}
      />
    );
  }
  const Component = current ?? CHROME[DEFAULT_ICON] ?? Square;
  return <Component data-testid={testId} data-icon={name ?? undefined} className={className} {...aria} />;
}

function FlagImage({
  code,
  name,
  label,
  boxClassName,
  className,
  testId,
}: {
  readonly code: string;
  readonly name: string;
  readonly label: string | undefined;
  /** The icon box's classes, for the fallback square. */
  readonly boxClassName: string;
  readonly className: string;
  readonly testId: string | undefined;
}): ReactNode {
  const [failed, setFailed] = useState(false);
  if (failed) {
    return (
      <Square
        data-testid={testId}
        data-icon={name}
        className={boxClassName}
        {...(label === undefined ? { 'aria-hidden': true } : { role: 'img', 'aria-label': label })}
      />
    );
  }
  return (
    <img
      src={`/ui/shell/flags/${code}.svg`}
      alt={label ?? ''}
      {...(label === undefined ? { 'aria-hidden': true } : {})}
      data-testid={testId}
      data-icon={name}
      onError={() => setFailed(true)}
      className={cn('inline-block shrink-0 rounded-sm border border-border object-cover', className)}
    />
  );
}
