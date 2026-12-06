/**
 * `FieldDisplayEditor` as `@kn/blocks` exports it (kn-dev spec p8/14 R27): a lazy chunk, so the
 * editor, which only setup draws, stays out of the end-user graph (kn-shell's B5), as
 * `JsonSchemaForm`'s icon picker does.
 */
import { Skeleton } from '@kn/ui';
import { lazy, type ReactNode, Suspense } from 'react';
import type { FieldDisplayEditorProps } from '../FieldDisplayEditor.tsx';

const Editor = lazy(async () => ({ default: (await import('../FieldDisplayEditor.tsx')).FieldDisplayEditor }));

export function FieldDisplayEditor(props: FieldDisplayEditorProps): ReactNode {
  return (
    <Suspense fallback={<Skeleton className="h-40 w-full" />}>
      <Editor {...props} />
    </Suspense>
  );
}
