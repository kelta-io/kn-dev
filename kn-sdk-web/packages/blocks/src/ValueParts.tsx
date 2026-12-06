/**
 * The parts a field value draws (kn-dev spec ops/ui-ledger R18), shared by `FieldValue` (the
 * standalone blocks) and `DisplayValue` (the core's tree). What each type shows is the core's
 * decision (`kn-ui-core` `display.rs`, R19); these only style it, and kn-apple draws the same.
 */
import { Badge, Button, cn, Icon, useT } from '@kn/ui';
import { type ReactNode, useState } from 'react';

export type ValueTone = 'success' | 'info' | 'warning' | 'danger' | 'neutral';

export interface ValueBadge {
  readonly text: string;
  readonly tone: ValueTone;
  /** A free color: the dot only, never the text or the background (C5). */
  readonly color?: string | undefined;
  /** The option's icon, drawn before the text in place of the dot (kn-dev spec p8/14 R11). */
  readonly icon?: string | undefined;
}

const TONES: readonly ValueTone[] = ['success', 'info', 'warning', 'danger', 'neutral'];

/** A picklist value's tone: its option's `tone`, else neutral. */
export function toneOf(tone: unknown): ValueTone {
  return TONES.find((each) => each === tone) ?? 'neutral';
}

const HEX = /^#[0-9a-fA-F]{6}$/;

/**
 * A model's `icon` member (kn-dev spec p8/14 R10: a reference's target collection, the record
 * header's collection): a set name the core chose, or undefined. Read as an own string member, so a
 * model from before the member draws as it did.
 */
export function iconOf(model: unknown): string | undefined {
  if (model === null || typeof model !== 'object') return undefined;
  const icon = Object.getOwnPropertyDescriptor(model, 'icon')?.value;
  return typeof icon === 'string' && icon !== '' ? icon : undefined;
}

/** A decorative icon before a value's text: the text beside it carries the meaning. */
export function LeadingIcon({ name }: { readonly name: string | undefined }): ReactNode {
  return name === undefined ? null : <Icon name={name} className="mr-1 inline-block size-3.5 align-[-2px]" />;
}

/**
 * A picklist's values as tone badges; a value's icon takes the dot's place, else its free color
 * becomes the dot (kn-dev spec p8/14 R11).
 */
export function ToneBadges({
  badges,
  testId,
  className,
}: {
  readonly badges: readonly ValueBadge[];
  readonly testId?: string | undefined;
  readonly className?: string | undefined;
}): ReactNode {
  return (
    <span data-testid={testId} className={cn('kn-picklist-value inline-flex flex-wrap gap-1', className)}>
      {badges.map((badge, index) => {
        const icon = typeof badge.icon === 'string' && badge.icon !== '' ? badge.icon : undefined;
        const dot = icon === undefined && badge.color !== undefined && HEX.test(badge.color) ? badge.color : undefined;
        return (
          <span
            // biome-ignore lint/suspicious/noArrayIndexKey: a multi-picklist may repeat a label
            key={`${badge.text}:${index}`}
            data-color={dot}
            className="contents"
            style={dot === undefined ? undefined : ({ '--kn-dot': dot } as Record<string, string>)}
          >
            {icon !== undefined ? (
              <Badge tone={badge.tone} icon={icon}>
                {badge.text}
              </Badge>
            ) : dot === undefined ? (
              <Badge tone={badge.tone}>{badge.text}</Badge>
            ) : (
              <Badge tone={badge.tone} className="[&>span:first-child]:bg-[var(--kn-dot)]">
                {badge.text}
              </Badge>
            )}
          </span>
        );
      })}
    </span>
  );
}

/** A copy button beside an email or URL link (R18). */
export function CopyButton({ value, testId }: { readonly value: string; readonly testId?: string | undefined }) {
  const t = useT();
  const [copied, setCopied] = useState(false);
  return (
    <Button
      variant="ghost"
      size="icon"
      testId={testId === undefined ? undefined : `${testId}-copy`}
      aria-label={copied ? t('blocks.value.copied') : t('blocks.value.copy', { value })}
      className="ml-1 size-6 align-middle text-muted-fg"
      onClick={(event) => {
        // A row or card that opens on click keeps its own click.
        event.stopPropagation();
        void navigator.clipboard?.writeText(value).then(
          () => setCopied(true),
          () => undefined,
        );
      }}
    >
      <Icon name={copied ? 'check' : 'copy'} className="size-3.5" />
    </Button>
  );
}

export interface JsonRow {
  readonly key: string;
  readonly text: string;
}

/**
 * A JSON object as key/value rows in mono, with a "View raw" toggle (R18). Inside another control
 * (`toggle: false`, a field's edit button) the rows show without the toggle: no control nests in
 * another.
 */
export function JsonRows({
  rows,
  more,
  raw,
  toggle = true,
  testId,
  className,
}: {
  readonly rows: readonly JsonRow[];
  readonly more: number;
  readonly raw: string;
  readonly toggle?: boolean;
  readonly testId?: string | undefined;
  readonly className?: string | undefined;
}): ReactNode {
  const t = useT();
  const [showRaw, setShowRaw] = useState(false);
  return (
    <div data-testid={testId} className={cn('flex w-full min-w-0 flex-col items-start gap-1', className)}>
      {showRaw ? (
        <pre
          data-testid={testId === undefined ? undefined : `${testId}-raw`}
          className="m-0 w-full whitespace-pre-wrap font-mono text-xs"
        >
          {raw}
        </pre>
      ) : (
        <>
          <dl className="m-0 grid w-full grid-cols-[minmax(0,max-content)_minmax(0,1fr)] gap-x-3 gap-y-0.5 font-mono text-xs">
            {rows.map((row) => (
              <div key={row.key} className="contents">
                <dt className="truncate text-muted-fg">{row.key}</dt>
                <dd className="m-0 break-all">{row.text}</dd>
              </div>
            ))}
          </dl>
          {more > 0 ? (
            <span className="text-muted-fg text-xs">{t('blocks.value.jsonMore', { count: more })}</span>
          ) : null}
        </>
      )}
      {toggle ? (
        <Button
          variant="link"
          size="sm"
          className="h-auto px-0 text-xs"
          testId={testId === undefined ? undefined : `${testId}-toggle`}
          aria-pressed={showRaw}
          onClick={(event) => {
            event.stopPropagation();
            setShowRaw((value) => !value);
          }}
        >
          {showRaw ? t('blocks.value.viewRows') : t('blocks.value.viewRaw')}
        </Button>
      ) : null}
    </div>
  );
}

/** A boolean (R18): a check and its text, or a dash with the text for assistive technology. */
export function CheckValue({
  checked,
  text,
  testId,
  className,
}: {
  readonly checked: boolean;
  readonly text: string;
  readonly testId?: string | undefined;
  readonly className?: string | undefined;
}): ReactNode {
  const t = useT();
  return checked ? (
    <span data-testid={testId} className={className}>
      <span className="inline-flex items-center gap-1 align-middle">
        <Icon name="check" className="size-4 shrink-0 text-success" />
        {text}
      </span>
    </span>
  ) : (
    <span data-testid={testId} className={cn('text-muted-fg', className)}>
      <span aria-hidden="true">{t('blocks.value.empty')}</span>
      <span className="sr-only">{text}</span>
    </span>
  );
}

/** A date's relative age beside it, in `muted-fg` (R18). */
export function AgeText({ age }: { readonly age: string | undefined }): ReactNode {
  return age === undefined ? null : <span className="ml-2 text-muted-fg text-xs">{age}</span>;
}
