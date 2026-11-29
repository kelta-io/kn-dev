/**
 * One value as the shared core displays it (`render-models/kn.record-list.v1` `$defs/display`,
 * kn-dev spec p2/46 R25): the core decided the text, the link and the flags; this draws them with
 * `FieldValue`'s markup.
 */
import type { RenderModelRecordListDisplay } from '@kn/protocol';
import { cn } from '@kn/ui';
import type { ReactNode } from 'react';
import { RouteLink } from '../context.tsx';

export interface DisplayValueProps {
  readonly value: RenderModelRecordListDisplay;
  readonly className?: string | undefined;
  readonly testId?: string | undefined;
}

export function DisplayValue({ value, className, testId }: DisplayValueProps): ReactNode {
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
  if (value.href !== undefined) {
    const external = !value.href.startsWith('tel:') && !value.href.startsWith('mailto:');
    return (
      <a
        data-testid={testId}
        href={value.href}
        {...(external ? { target: '_blank', rel: 'noopener noreferrer' } : {})}
        className={cn('break-all text-primary underline-offset-4 hover:underline', className)}
      >
        {value.text}
      </a>
    );
  }
  if (value.link !== undefined) {
    return (
      <RouteLink
        route={value.link.route}
        params={value.link.params}
        testId={testId}
        className={cn('text-primary underline-offset-4 hover:underline', className)}
      >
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
  return (
    <span data-testid={testId} className={cn(value.multiline === true && 'whitespace-pre-line', className)}>
      {value.text}
    </span>
  );
}
