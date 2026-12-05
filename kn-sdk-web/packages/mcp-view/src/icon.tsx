/**
 * The view app's stand-in for `@kn/ui`'s `Icon.tsx` (kn-dev spec p8/14 R9): the build resolves
 * every import of it here (`scripts/build.ts`, `ownIcon`), so the one file holds no per-icon module.
 * A name draws `<use>` of its symbol in the inline sheet (`icon-sheet.ts`), an alias its target's;
 * `flag:<code>` draws the upper-case code in a neutral badge, since the host's sandbox fetches no
 * image. A name the sheet does not hold draws `square` (R6). Same exports and ARIA as `@kn/ui`.
 */
import { type ReactNode, useSyncExternalStore } from 'react';
import { cn } from '../../ui/src/cn.ts';
import type { Tone } from '../../ui/src/tokens.ts';
import { sheetNames, subscribeSheet, symbolId } from './icon-sheet.ts';

export const DEFAULT_ICON = 'square';
/** Every name is drawn from the inline sheet; none is a separate chrome import here. */
export const CHROME_ICON_NAMES: readonly string[] = [];
export const ICON_NAME_PATTERN = /^(?:[a-z0-9]+(?:-[a-z0-9]+)*|flag:[a-z]{2})$/;
const FLAG = /^flag:([a-z]{2})$/;

export function hasChromeIcon(name: string): boolean {
  return sheetNames()?.has(name) ?? false;
}

/** No module is loaded here: the sheet draws every name. */
export function loadIcon(_name: string): Promise<null> {
  return Promise.resolve(null);
}

/** A drawn icon's box: 12, 16 (the default) or 24 px, as `@kn/ui` draws it. */
export type IconSize = 'sm' | 'md' | 'lg';

const SIZES: Readonly<Record<IconSize, string>> = { sm: 'size-3', md: 'size-4', lg: 'size-6' };
const FLAG_HEIGHTS: Readonly<Record<IconSize, string>> = { sm: 'h-2.25', md: 'h-3', lg: 'h-4.5' };
const TONE_COLORS: Readonly<Record<Tone, string>> = {
  success: 'text-success',
  info: 'text-info',
  warning: 'text-warning',
  danger: 'text-danger',
  neutral: 'text-muted-fg',
};

export interface IconProps {
  readonly name: string | null | undefined;
  readonly label?: string;
  readonly tone?: Tone | undefined;
  readonly size?: IconSize | undefined;
  readonly className?: string;
  readonly testId?: string | undefined;
}

export function Icon({ name, label, tone, size = 'md', className, testId }: IconProps): ReactNode {
  const toneColor = tone === undefined ? undefined : TONE_COLORS[tone];
  const names = useSyncExternalStore(subscribeSheet, sheetNames, sheetNames);
  const aria = label === undefined ? { 'aria-hidden': true } : { role: 'img', 'aria-label': label };
  const flag = name === null || name === undefined ? null : FLAG.exec(name);
  if (flag !== null) {
    return (
      <span
        data-testid={testId}
        data-icon={name ?? undefined}
        className={cn(
          'inline-flex shrink-0 items-center rounded-sm border border-border bg-accent px-0.5 font-semibold text-[9px] text-muted-fg leading-none',
          FLAG_HEIGHTS[size],
          className,
        )}
        {...aria}
      >
        {(flag[1] ?? '').toUpperCase()}
      </span>
    );
  }
  const valid = typeof name === 'string' && ICON_NAME_PATTERN.test(name);
  // Until the sheet is installed every valid name keeps its own reference: `<use>` resolves once the
  // symbol exists. After, a name the sheet lacks draws the default.
  const drawn = valid && (names === null || names.has(name)) ? name : DEFAULT_ICON;
  return (
    <svg
      data-testid={testId}
      data-icon={name ?? undefined}
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth={2}
      strokeLinecap="round"
      strokeLinejoin="round"
      className={cn('lucide shrink-0', SIZES[size], toneColor, className)}
      role={label === undefined ? undefined : 'img'}
      aria-label={label}
      aria-hidden={label === undefined ? true : undefined}
    >
      <use href={`#${symbolId(drawn)}`} />
    </svg>
  );
}
