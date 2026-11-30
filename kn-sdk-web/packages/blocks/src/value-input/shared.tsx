/**
 * What the value inputs of kn-dev spec p2/45 R5 draw besides their control: the node's error for
 * a wrong `state`/`field` (`status: "invalid"`), nothing while a form loads or for a hidden field,
 * and a read-only field's value. The core decides each; the renderer only draws it.
 */
import type { RenderModelRecordListDisplay } from '@kn/protocol';
import { ErrorMessage } from '@kn/ui';
import type { ReactNode } from 'react';
import { ModelValue } from '../record-page.tsx';

type NotReady =
  | { readonly status: 'loading' | 'hidden' }
  | { readonly status: 'readOnly'; readonly label: string; readonly value: RenderModelRecordListDisplay }
  | { readonly status: 'invalid'; readonly prop: string; readonly errorText: string };

/** The drawing of a model that is not `ready`, or `undefined` for a ready one. */
export function notReady(model: { readonly status: string } | undefined, root: string): ReactNode | undefined {
  if (model === undefined) return null;
  const shown = model as NotReady | { readonly status: 'ready' };
  switch (shown.status) {
    case 'ready':
      return undefined;
    case 'invalid':
      return <ErrorMessage testId={root} title={shown.errorText} />;
    case 'readOnly':
      return (
        <dl data-testid={root} data-state="read-only" className="m-0 flex min-w-0 flex-col gap-1">
          <dt className="font-medium text-muted-fg text-xs">{shown.label}</dt>
          <dd className="m-0 min-w-0 text-fg">
            <ModelValue value={shown.value} />
          </dd>
        </dl>
      );
    default:
      return null;
  }
}

/** A polite live region whose text is the core's last announcement. */
export function Announce({ text }: { readonly text: string | null | undefined }): ReactNode {
  return (
    <span aria-live="polite" className="sr-only">
      {text ?? ''}
    </span>
  );
}
