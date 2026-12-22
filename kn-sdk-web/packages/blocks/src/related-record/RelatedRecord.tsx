/**
 * `kn.related-record` (kn-dev spec p8/29 R1, R5, R10): the referenced record of a field of the
 * enclosing record detail, as a card or as a chip that opens the card on hover or focus. The core
 * reads the target as the caller and builds the model (`render-models/kn.related-record.v1`); this
 * draws it. A peek on a reference value in a detail's field list is the same `PeekAnchor`.
 */
import { ErrorMessage, Skeleton, useT } from '@kn/ui';
import type { ReactNode } from 'react';
import { ModelValue } from '../record-page.tsx';
import type { ViewComponentProps } from '../view-runtime/registry.tsx';
import type { PeekModel, RelatedRecordModel } from './model.ts';
import { PeekAnchor, PeekCard } from './Peek.tsx';

/** The chip: the target's display value as a link, with the peek on hover or focus. */
function Chip({
  peek,
  field,
  dispatch,
}: {
  readonly peek: PeekModel;
  readonly field: string;
  readonly dispatch: ViewComponentProps['dispatch'];
}): ReactNode {
  const value = peek.value;
  if (value === undefined) {
    return <PeekCard peek={peek} testId="related-record-chip-state" />;
  }
  // The chip follows the target's route; the core puts it on the value, else on `open`.
  const shown = value.link === undefined && peek.open !== undefined ? { ...value, link: peek.open } : value;
  return (
    <PeekAnchor peek={peek} field={field} name={value.text} dispatch={dispatch}>
      {(describedBy) =>
        shown.link === undefined ? (
          // No route known yet (the target is not read): the label still takes focus, so Tab opens the peek.
          // biome-ignore lint/a11y/noNoninteractiveTabindex: the peek's trigger when the value has no link yet
          <span tabIndex={0} aria-describedby={describedBy}>
            <ModelValue value={shown} testId="related-record-link" />
          </span>
        ) : (
          <ModelValue value={shown} describedBy={describedBy} testId="related-record-link" />
        )
      }
    </PeekAnchor>
  );
}

/** `kn.related-record` in a view. */
export function RelatedRecordNode({ model, props, dispatch }: ViewComponentProps<RelatedRecordModel>): ReactNode {
  const t = useT();
  if (model === undefined) return null;
  if (model.status === 'unknown') {
    return <ErrorMessage testId="related-record-unknown" title={model.errorText} />;
  }
  if (model.status !== 'ready') {
    // `hidden` (the caller may not read the field) and `noRecord` draw nothing; `loading` a skeleton.
    return model.status === 'loading' ? (
      <div data-testid="related-record-loading" role="status" aria-label={t('blocks.relatedRecord.loading')}>
        <Skeleton className="h-16 w-64" />
      </div>
    ) : null;
  }
  const field = typeof props.field === 'string' ? props.field : '';
  if (model.variant === 'chip') {
    return (
      <span data-testid="related-record" className="inline-flex min-w-0">
        <Chip peek={model.peek} field={field} dispatch={dispatch} />
      </span>
    );
  }
  return (
    <section
      data-testid="related-record"
      aria-label={model.title}
      className="rounded-lg border border-border bg-surface p-3"
    >
      <PeekCard peek={model.peek} />
    </section>
  );
}
