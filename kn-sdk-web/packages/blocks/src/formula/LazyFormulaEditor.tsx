/**
 * `FormulaEditor` as `@kn/blocks` exports it (kn-dev spec p8/40 R38): a lazy chunk, as
 * `FieldDisplayEditor` is, so only a page that edits a formula loads it.
 */
import { Skeleton } from '@kn/ui';
import { lazy, type ReactNode, Suspense } from 'react';
import type { FormulaEditorProps } from './FormulaEditor.tsx';

const Editor = lazy(async () => ({ default: (await import('./FormulaEditor.tsx')).FormulaEditor }));

export function FormulaEditor(props: FormulaEditorProps): ReactNode {
  return (
    <Suspense fallback={<Skeleton className="h-40 w-full" />}>
      <Editor {...props} />
    </Suspense>
  );
}
