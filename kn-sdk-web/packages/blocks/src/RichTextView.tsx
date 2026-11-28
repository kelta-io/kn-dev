/**
 * A `rich-text.v1` document as React elements (kn-dev spec ops/ui-portability R32): each block and
 * inline is an element of its own, never HTML (`dangerouslySetInnerHTML` is not used). A link is
 * an anchor only when its href passes `hrefIsValid`, and then opens with `rel="noopener noreferrer"`.
 */

import { cn } from '@kn/ui';
import type { ReactNode } from 'react';
import {
  hrefIsValid,
  type RichTextBlock,
  type RichTextDocument,
  type RichTextInline,
  type RichTextText,
} from './richText.ts';

/** The look of each mark. */
const MARK_CLASS: Readonly<Record<string, string>> = {
  bold: 'font-semibold',
  code: 'font-mono',
  italic: 'italic',
  strike: 'line-through',
  underline: 'underline',
};

function TextRun({ text }: { readonly text: RichTextText }): ReactNode {
  const marks = text.marks ?? [];
  if (marks.length === 0) {
    return text.text;
  }
  const className = marks.map((mark) => MARK_CLASS[mark]).join(' ');
  return marks.includes('code') ? (
    <code className={className}>{text.text}</code>
  ) : (
    <span className={className}>{text.text}</span>
  );
}

function Inlines({ children, links }: { readonly children: readonly RichTextInline[]; readonly links: boolean }) {
  return children.map((inline, i) => {
    const key = `${i}`;
    if (inline.type === 'break') {
      return <br key={key} />;
    }
    if (inline.type === 'text') {
      return <TextRun key={key} text={inline} />;
    }
    const texts = inline.children.map((text, j) => (
      // biome-ignore lint/suspicious/noArrayIndexKey: a document's nodes have no identity; the view is redrawn whole.
      <TextRun key={j} text={text} />
    ));
    return links && hrefIsValid(inline.href) ? (
      <a
        key={key}
        href={inline.href}
        target="_blank"
        rel="noopener noreferrer"
        className="text-primary underline-offset-4 hover:underline"
      >
        {texts}
      </a>
    ) : (
      <span key={key}>{texts}</span>
    );
  });
}

const HEADING_CLASS = ['', 'font-semibold text-xl', 'font-semibold text-lg', 'font-semibold text-base'] as const;

function Block({ block, links }: { readonly block: RichTextBlock; readonly links: boolean }): ReactNode {
  switch (block.type) {
    case 'paragraph':
      return (
        <p>
          <Inlines links={links}>{block.children}</Inlines>
        </p>
      );
    case 'heading': {
      const Tag = `h${block.level + 2}` as 'h3' | 'h4' | 'h5';
      return (
        <Tag className={HEADING_CLASS[block.level]}>
          <Inlines links={links}>{block.children}</Inlines>
        </Tag>
      );
    }
    case 'quote':
      return (
        <blockquote className="border-border border-l-2 pl-3 text-muted-fg">
          {block.children.map((paragraph, i) => (
            // biome-ignore lint/suspicious/noArrayIndexKey: a document's nodes have no identity; the view is redrawn whole.
            <Block key={i} block={paragraph} links={links} />
          ))}
        </blockquote>
      );
    case 'list': {
      const List = block.ordered ? 'ol' : 'ul';
      return (
        <List className={cn('pl-6', block.ordered ? 'list-decimal' : 'list-disc')}>
          {block.items.map((item, i) => (
            // biome-ignore lint/suspicious/noArrayIndexKey: a document's nodes have no identity; the view is redrawn whole.
            <li key={i}>
              {item.children.map((child, j) => (
                // biome-ignore lint/suspicious/noArrayIndexKey: a document's nodes have no identity; the view is redrawn whole.
                <Block key={j} block={child} links={links} />
              ))}
            </li>
          ))}
        </List>
      );
    }
  }
}

export interface RichTextViewProps {
  readonly document: RichTextDocument;
  /** False inside another control (a button): links show as text. */
  readonly links: boolean;
  readonly testId?: string | undefined;
  readonly className?: string | undefined;
}

/**
 * The document's blocks. Headings start at `h3`, below the page's and the section's headings.
 * ARIA: native paragraphs, headings, quotes, lists and links.
 */
export function RichTextView({ document, links, testId, className }: RichTextViewProps): ReactNode {
  return (
    <div data-testid={testId} className={cn('flex flex-col gap-2', className)}>
      {document.children.map((block, i) => (
        // biome-ignore lint/suspicious/noArrayIndexKey: a document's nodes have no identity; the view is redrawn whole.
        <Block key={i} block={block} links={links} />
      ))}
    </div>
  );
}
