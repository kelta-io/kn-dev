/**
 * One value as the shared core displays it (`render-models/kn.record-list.v1` `$defs/display`,
 * kn-dev spec p2/46 R25): the core decided the text, the link and the flags (kn-dev spec
 * ops/ui-ledger R18, R19: badges, check, age, JSON rows, copy); this draws them with `FieldValue`'s
 * markup and `ValueParts`. A field display's `icon` draws before the text (decorative) and its
 * `tone` draws the value as Ledger's tone badge with its text (kn-dev spec p8/14 R23, ops/ui-ledger
 * R5: never color alone); a picklist's badges take the tone too.
 */
import type { RenderModelRecordListDisplay } from '@kn/protocol';
import { Badge, cn } from '@kn/ui';
import type { ReactNode } from 'react';
import { RouteLink } from '../context.tsx';
import { AgeText, CheckValue, CopyButton, iconOf, JsonRows, LeadingIcon, ToneBadges, toneOf } from '../ValueParts.tsx';

export interface DisplayValueProps {
  readonly value: RenderModelRecordListDisplay;
  readonly className?: string | undefined;
  readonly testId?: string | undefined;
  /** False inside another control (a cell's button): no copy button or raw toggle nests in it. */
  readonly interactive?: boolean;
  /** The id of what describes a link value while it is open (a peek's card, kn-dev spec p8/29 R13). */
  readonly describedBy?: string | undefined;
}

export function DisplayValue({
  value,
  className,
  testId,
  interactive = true,
  describedBy,
}: DisplayValueProps): ReactNode {
  if (value.error !== undefined) {
    return (
      <span data-testid={testId} className={cn('inline-flex flex-col', className)}>
        <span>{value.text}</span>
        <span role="status" className="block whitespace-normal text-danger">
          {value.error}
        </span>
      </span>
    );
  }
  if (value.empty === true) {
    return (
      <span data-testid={testId} className={cn('text-muted-fg', className)}>
        {value.text}
      </span>
    );
  }
  if (value.unavailable !== undefined) {
    return (
      <span data-testid={testId} title={value.unavailable} className={cn('text-muted-fg', className)}>
        <span aria-hidden="true">{value.text}</span>
        <span className="sr-only">{value.unavailable}</span>
      </span>
    );
  }
  const tone = value.tone === undefined ? undefined : toneOf(value.tone);
  if (value.badges !== undefined && value.badges.length > 0) {
    const badges = tone === undefined ? value.badges : value.badges.map((badge) => ({ ...badge, tone }));
    return <ToneBadges badges={badges} testId={testId} className={className} />;
  }
  if (value.check !== undefined) {
    return <CheckValue checked={value.check} text={value.text} testId={testId} className={className} />;
  }
  if (value.rows !== undefined) {
    return (
      <JsonRows
        rows={value.rows}
        more={value.more ?? 0}
        raw={value.text}
        toggle={interactive}
        testId={testId}
        className={className}
      />
    );
  }
  if (value.href !== undefined) {
    const external = !value.href.startsWith('tel:') && !value.href.startsWith('mailto:');
    const link = (
      <a
        data-testid={testId}
        href={value.href}
        {...(external ? { target: '_blank', rel: 'noopener noreferrer' } : {})}
        className={cn('break-all text-primary underline-offset-4 hover:underline', className)}
      >
        {value.text}
      </a>
    );
    return value.copy === true && interactive ? (
      <span className="inline-flex items-center">
        {link}
        <CopyButton value={value.text} testId={testId} />
      </span>
    ) : (
      link
    );
  }
  if (value.link !== undefined) {
    return (
      <RouteLink
        route={value.link.route}
        params={value.link.params}
        testId={testId}
        aria-describedby={describedBy}
        className={cn('text-primary underline-offset-4 hover:underline', className)}
      >
        <LeadingIcon name={iconOf(value)} />
        {value.text}
      </RouteLink>
    );
  }
  if (value.code === true) {
    return (
      <pre data-testid={testId} className={cn('m-0 whitespace-pre-wrap font-mono text-xs', className)}>
        {value.text}
      </pre>
    );
  }
  if (tone !== undefined) {
    // R23: the rule's tone as a tone badge with the text; its icon in the dot's place.
    return (
      <span data-testid={testId} className={cn('inline-flex items-center', className)}>
        <Badge tone={tone} icon={iconOf(value)} className={cn(value.numeric === true && 'tabular-nums')}>
          {value.text}
        </Badge>
        <AgeText age={value.age} />
      </span>
    );
  }
  return (
    <span
      data-testid={testId}
      className={cn(
        value.multiline === true && 'whitespace-pre-line',
        value.numeric === true && 'tabular-nums',
        className,
      )}
    >
      <LeadingIcon name={iconOf(value)} />
      {value.text}
      <AgeText age={value.age} />
    </span>
  );
}
