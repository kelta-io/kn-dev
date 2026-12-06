import { Avatar as RadixAvatar } from 'radix-ui';
import type { ComponentPropsWithRef, ReactNode } from 'react';
import { cn } from './cn.ts';
import { Icon } from './Icon.tsx';
import { useT } from './i18n.tsx';

export interface SurfaceProps extends ComponentPropsWithRef<'div'> {
  readonly testId?: string | undefined;
}

/** A bordered surface. ARIA: none; give it a heading inside when it stands for a section. */
export function Surface({ className, testId, ...rest }: SurfaceProps): ReactNode {
  return (
    <div
      data-testid={testId}
      className={cn('rounded-lg border border-border bg-surface p-3 text-fg', className)}
      {...rest}
    />
  );
}

export interface BadgeProps {
  /** The label as content (code); a view gives `label` instead. */
  readonly children?: ReactNode;
  /** The label as text (a view's bindable prop); `children` wins when both are given. */
  readonly label?: string | undefined;
  /** An icon of the set, drawn before the label in place of the dot (kn-dev spec p8/14 R11). */
  readonly icon?: string | null | undefined;
  readonly tone?: 'neutral' | 'primary' | 'success' | 'info' | 'warning' | 'danger';
  readonly testId?: string | undefined;
  readonly className?: string;
}

/** Each tone's text on its 12% tint (kn-dev spec ops/ui-ledger R4, R5; `styles/theme.css`). */
export const BADGE_TONES = {
  neutral: 'tone-neutral',
  primary: 'tone-primary',
  success: 'tone-success',
  info: 'tone-info',
  warning: 'tone-warning',
  danger: 'tone-danger',
} as const;

/**
 * A short status label (kn-dev spec ops/ui-ledger R14): a 22 px pill, the tone's text on its tint
 * and a 6 px dot, or a decorative icon in the dot's place (kn-dev spec p8/14 R11). Its text carries
 * the meaning; the color, the dot and the icon only repeat it.
 */
export function Badge({ children, label, icon, tone = 'neutral', testId, className }: BadgeProps): ReactNode {
  const hasIcon = typeof icon === 'string' && icon !== '';
  return (
    <span
      data-testid={testId}
      data-tone={tone}
      className={cn(
        'inline-flex h-5.5 max-w-full items-center gap-1.5 rounded-full px-2 font-medium text-xs leading-none',
        BADGE_TONES[tone],
        className,
      )}
    >
      {hasIcon ? (
        <Icon name={icon} size="sm" />
      ) : (
        <span aria-hidden className="size-1.5 shrink-0 rounded-full bg-current" />
      )}
      <span className="truncate">{children ?? label}</span>
    </span>
  );
}

export interface AvatarProps {
  /** The person's name: the accessible name and the initials. */
  readonly name: string;
  readonly src?: string;
  readonly testId?: string | undefined;
  readonly className?: string;
}

export function initialsOf(name: string): string {
  const words = name
    .trim()
    .split(/[\s@._-]+/)
    .filter((word) => word.length > 0);
  return words
    .slice(0, 2)
    .map((word) => word[0]?.toUpperCase() ?? '')
    .join('');
}

/**
 * A person's picture or initials (Radix Avatar). Images load only from the app origin (CSP).
 * ARIA: `role="img"` labelled with the name.
 */
export function Avatar({ name, src, testId, className }: AvatarProps): ReactNode {
  const t = useT();
  return (
    <RadixAvatar.Root
      data-testid={testId}
      role="img"
      aria-label={name}
      className={cn(
        'inline-flex size-8 shrink-0 items-center justify-center overflow-hidden rounded-full bg-accent',
        className,
      )}
    >
      {src === undefined ? null : <RadixAvatar.Image src={src} alt="" className="size-full object-cover" />}
      <RadixAvatar.Fallback aria-hidden className="font-medium text-fg text-xs">
        {t('ui.avatar.fallback', { initials: initialsOf(name) })}
      </RadixAvatar.Fallback>
    </RadixAvatar.Root>
  );
}

export interface SkeletonProps {
  readonly className?: string;
  readonly testId?: string | undefined;
}

/** A loading placeholder. Decorative: the busy region around it carries `aria-busy`. */
export function Skeleton({ className, testId }: SkeletonProps): ReactNode {
  return <div data-testid={testId} aria-hidden className={cn('animate-pulse rounded-md bg-muted', className)} />;
}

export interface EmptyStateProps {
  readonly title: string;
  readonly description?: string;
  readonly icon?: string;
  /** A call to action (a `Button`). */
  readonly action?: ReactNode;
  readonly testId?: string | undefined;
}

/** What a list shows with nothing in it. ARIA: plain text with a heading-free title. */
export function EmptyState({
  title,
  description,
  icon = 'folder',
  action,
  testId = 'empty-state',
}: EmptyStateProps): ReactNode {
  return (
    <div
      data-testid={testId}
      className="kn-empty-state flex flex-col items-center gap-2 rounded-lg border border-border border-dashed bg-surface p-8 text-center"
    >
      <span className="inline-flex size-10 items-center justify-center rounded-full bg-accent">
        <Icon name={icon} className="size-5 text-muted-fg" />
      </span>
      <p className="font-semibold text-fg">{title}</p>
      {description === undefined ? null : <p className="text-muted-fg text-sm">{description}</p>}
      {action}
    </div>
  );
}

export interface LiveRegionProps {
  readonly message: string;
  readonly politeness?: 'polite' | 'assertive';
  readonly testId?: string | undefined;
}

/**
 * Announces `message` to screen readers without showing it (route titles, results counts).
 * ARIA: `role="status"` (polite) or `role="alert"` (assertive), `aria-atomic`.
 */
export function LiveRegion({ message, politeness = 'polite', testId }: LiveRegionProps): ReactNode {
  return (
    <div
      data-testid={testId}
      role={politeness === 'assertive' ? 'alert' : 'status'}
      aria-live={politeness}
      aria-atomic="true"
      className="sr-only"
    >
      {message}
    </div>
  );
}
