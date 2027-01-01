/**
 * `kn.text` (kn-dev spec p11/04 R33): the author's own words, from the core's checked document. A
 * document the core refused has none, and draws nothing.
 */

import type { RenderModelText } from '@kn/protocol';
import type { ReactNode } from 'react';
import { RichTextView } from '../RichTextView.tsx';
import { isRichTextDocument } from '../richText.ts';
import type { ViewComponentProps } from '../view-runtime/registry.tsx';

/** ARIA: native headings, paragraphs, lists and links. */
export function TextNode({ model }: ViewComponentProps<RenderModelText>): ReactNode {
  return isRichTextDocument(model?.document) ? <RichTextView document={model.document} links testId="kn-text" /> : null;
}
