/**
 * The View's stand-in for `@kn/blocks`' `RichTextEditor` (kn-dev spec p8/10 R14): every View
 * session is read-only, so no field is editable and no block mounts the editor. The build resolves
 * `RichTextEditor.tsx` here (`scripts/build.ts`, `noRichTextEditor`), which keeps Lexical out of the
 * one-file budget (p8/08 R7). Should a control ever mount it, it draws nothing it could write.
 */
import type { ReactNode } from 'react';
import type { RichTextEditorProps } from '../../blocks/src/RichTextEditor.tsx';

export type { RichTextEditorProps };

export function RichTextEditor(_props: RichTextEditorProps): ReactNode {
  return null;
}
