/**
 * The `rich_text` control (kn-dev spec ops/ui-portability R32, spec p2/05 → UI contract): a
 * Lexical editor over a `rich-text.v1` document. Loaded on demand (`FieldControl` imports it
 * lazily), so pages without rich text never fetch Lexical.
 *
 * The document maps to Lexical nodes and back directly ({@link $importDocument},
 * {@link $exportDocument}): no HTML is read or written on the way to a save. A paste with HTML goes
 * through the TS mirror of the server's importer (`importHtml` in `richText.ts`), so Lexical's
 * own clipboard import (a `DOMParser` the shell's Trusted Types policy refuses) never runs.
 *
 * Mapping: paragraphs, headings (h1–h3), links, breaks and the five marks map one to one. A
 * Lexical quote holds inline content, so a quote's paragraphs are its lines (split at breaks on
 * the way back). A list item's blocks fill one Lexical list item, separated by breaks; a nested
 * list is a list item of its own (Lexical's form), joined to the item before it on the way back.
 */

import { cn, type FieldAria, Icon, useT } from '@kn/ui';
import { $insertGeneratedNodes } from '@lexical/clipboard';
import { createEmptyHistoryState, registerHistory } from '@lexical/history';
import { $createLinkNode, $isLinkNode, LinkNode } from '@lexical/link';
import {
  $createListItemNode,
  $createListNode,
  $isListItemNode,
  $isListNode,
  INSERT_ORDERED_LIST_COMMAND,
  INSERT_UNORDERED_LIST_COMMAND,
  ListItemNode,
  ListNode,
  registerList,
} from '@lexical/list';
import {
  $createHeadingNode,
  $createQuoteNode,
  $isHeadingNode,
  $isQuoteNode,
  HeadingNode,
  QuoteNode,
  registerRichText,
} from '@lexical/rich-text';
import { mergeRegister } from '@lexical/utils';
import {
  $createLineBreakNode,
  $createParagraphNode,
  $createTextNode,
  $getRoot,
  $getSelection,
  $isElementNode,
  $isLineBreakNode,
  $isRangeSelection,
  $isTextNode,
  COMMAND_PRIORITY_HIGH,
  createEditor,
  type EditorThemeClasses,
  type ElementNode,
  FORMAT_TEXT_COMMAND,
  type LexicalEditor,
  type LexicalNode,
  PASTE_COMMAND,
  type TextFormatType,
} from 'lexical';
import { type FocusEvent, type ReactNode, useEffect, useRef, useState } from 'react';
import {
  canonicalize,
  hrefIsValid,
  importHtml,
  MARKS,
  type RichTextBlock,
  type RichTextDocument,
  type RichTextInline,
  type RichTextList,
  type RichTextMark,
  type RichTextParagraph,
  type RichTextText,
} from './richText.ts';

/** Tag of the editor's own imports: they are not edits. */
const IMPORT = 'kn-import';

/** Classes only where the editor needs them to show a format (underline and strikethrough are spans). */
const THEME: EditorThemeClasses = {
  text: {
    underline: 'underline',
    strikethrough: 'line-through',
    underlineStrikethrough: '[text-decoration-line:underline_line-through]',
  },
};

/** The editor's look, by element. */
const CONTENT = [
  '[&_h1]:font-semibold [&_h1]:text-2xl [&_h2]:font-semibold [&_h2]:text-xl [&_h3]:font-semibold [&_h3]:text-lg',
  '[&_ul]:list-disc [&_ul]:pl-6 [&_ol]:list-decimal [&_ol]:pl-6',
  '[&_blockquote]:border-border [&_blockquote]:border-l-2 [&_blockquote]:pl-3 [&_blockquote]:text-muted-fg',
  '[&_a]:text-primary [&_a]:underline [&_code]:font-mono [&_p]:min-h-5',
].join(' ');

/** A document mark as Lexical's text format. */
const FORMAT_OF: Readonly<Record<RichTextMark, TextFormatType>> = {
  bold: 'bold',
  code: 'code',
  italic: 'italic',
  strike: 'strikethrough',
  underline: 'underline',
};

// --- document → nodes --------------------------------------------------------------------------

function $textNode(text: RichTextText): LexicalNode {
  const node = $createTextNode(text.text);
  for (const mark of text.marks ?? []) {
    node.toggleFormat(FORMAT_OF[mark]);
  }
  return node;
}

function $inlineNodes(children: readonly RichTextInline[]): LexicalNode[] {
  return children.map((child) => {
    if (child.type === 'text') {
      return $textNode(child);
    }
    if (child.type === 'break') {
      return $createLineBreakNode();
    }
    const link = $createLinkNode(child.href);
    link.append(...child.children.map($textNode));
    return link;
  });
}

/** An item's blocks as list items: inline blocks fill one item, a nested list is an item of its own. */
function $listItems(blocks: readonly RichTextBlock[]): ListItemNode[] {
  const items: ListItemNode[] = [];
  let current: ListItemNode | null = null;
  for (const block of blocks) {
    if (block.type === 'list') {
      const nested = $createListItemNode();
      nested.append($listNode(block));
      items.push(nested);
      current = null;
      continue;
    }
    const lines = block.type === 'quote' ? block.children.map((p) => p.children) : [block.children];
    for (const line of lines) {
      if (current === null) {
        current = $createListItemNode();
        items.push(current);
      } else {
        current.append($createLineBreakNode());
      }
      current.append(...$inlineNodes(line));
    }
  }
  return items.length === 0 ? [$createListItemNode()] : items;
}

function $listNode(block: RichTextList): ListNode {
  const list = $createListNode(block.ordered ? 'number' : 'bullet');
  for (const item of block.items) {
    list.append(...$listItems(item.children));
  }
  return list;
}

function $blockNode(block: RichTextBlock): ElementNode {
  switch (block.type) {
    case 'paragraph':
      return $createParagraphNode().append(...$inlineNodes(block.children));
    case 'heading':
      return $createHeadingNode(`h${block.level}`).append(...$inlineNodes(block.children));
    case 'quote': {
      const quote = $createQuoteNode();
      block.children.forEach((paragraph, i) => {
        if (i > 0) {
          quote.append($createLineBreakNode());
        }
        quote.append(...$inlineNodes(paragraph.children));
      });
      return quote;
    }
    case 'list':
      return $listNode(block);
  }
}

/** The document's top-level nodes. */
function $documentNodes(document: RichTextDocument): ElementNode[] {
  return document.children.map($blockNode);
}

/** Puts `document` in the editor, replacing its content. */
function $importDocument(document: RichTextDocument): void {
  const root = $getRoot();
  root.clear();
  root.append(...$documentNodes(document));
  if (root.isEmpty()) {
    root.append($createParagraphNode());
  }
}

// --- nodes → document --------------------------------------------------------------------------

function textOf(node: LexicalNode): RichTextText {
  const text = node.getTextContent();
  const marks = $isTextNode(node) ? MARKS.filter((mark) => node.hasFormat(FORMAT_OF[mark])) : [];
  return marks.length === 0 ? { type: 'text', text } : { type: 'text', text, marks };
}

function inlinesOf(element: ElementNode): RichTextInline[] {
  const out: RichTextInline[] = [];
  for (const child of element.getChildren()) {
    if ($isLineBreakNode(child)) {
      out.push({ type: 'break' });
    } else if ($isLinkNode(child)) {
      const children = child.getChildren().map(textOf);
      const href = child.getURL();
      if (hrefIsValid(href)) {
        out.push({ type: 'link', href, children });
      } else {
        out.push(...children);
      }
    } else if ($isElementNode(child)) {
      out.push(...inlinesOf(child));
    } else {
      out.push(textOf(child));
    }
  }
  return out;
}

/** A quote's lines (split at its breaks) as paragraphs. */
function quoteOf(element: ElementNode): RichTextParagraph[] {
  if (element.isEmpty()) {
    return [];
  }
  const lines: RichTextInline[][] = [[]];
  for (const inline of inlinesOf(element)) {
    if (inline.type === 'break') {
      lines.push([]);
    } else {
      lines[lines.length - 1]?.push(inline);
    }
  }
  return lines.map((children) => ({ type: 'paragraph', children }));
}

function listOf(list: ListNode): RichTextList {
  const items: RichTextBlock[][] = [];
  for (const child of list.getChildren()) {
    if (!$isListItemNode(child)) {
      continue;
    }
    const children = child.getChildren();
    const nested = children.length === 1 && $isListNode(children[0]) ? children[0] : null;
    if (nested !== null) {
      const last = items.at(-1);
      if (last === undefined) {
        items.push([listOf(nested)]);
      } else {
        last.push(listOf(nested));
      }
    } else {
      items.push([{ type: 'paragraph', children: inlinesOf(child) }]);
    }
  }
  return {
    type: 'list',
    ordered: list.getListType() === 'number',
    items: (items.length === 0 ? [[]] : items).map((children) => ({ children })),
  };
}

function blockOf(node: LexicalNode): RichTextBlock {
  if ($isHeadingNode(node)) {
    const tag = node.getTag();
    return { type: 'heading', level: tag === 'h1' ? 1 : tag === 'h2' ? 2 : 3, children: inlinesOf(node) };
  }
  if ($isQuoteNode(node)) {
    return { type: 'quote', children: quoteOf(node) };
  }
  if ($isListNode(node)) {
    return listOf(node);
  }
  if ($isElementNode(node)) {
    return { type: 'paragraph', children: inlinesOf(node) };
  }
  return { type: 'paragraph', children: [textOf(node)] };
}

/** The editor's content as a canonical document. */
function $exportDocument(): RichTextDocument {
  return canonicalize({ type: 'doc', version: 1, children: $getRoot().getChildren().map(blockOf) });
}

function $pasteDocument(editor: LexicalEditor, document: RichTextDocument): boolean {
  const selection = $getSelection();
  if (selection === null) {
    return false;
  }
  $insertGeneratedNodes(editor, $documentNodes(document), selection);
  return true;
}

export interface RichTextEditorProps {
  readonly aria: FieldAria;
  /** The value, a `rich-text.v1` document. */
  readonly value: RichTextDocument;
  /** The edited value, in canonical form. */
  readonly onChange: (document: RichTextDocument) => void;
  readonly onBlur: (() => void) | undefined;
  readonly disabled: boolean;
  readonly testId: string;
}

const FORMATS: ReadonlyArray<{ readonly format: TextFormatType; readonly icon: string; readonly label: string }> = [
  { format: 'bold', icon: 'bold', label: 'blocks.richText.bold' },
  { format: 'italic', icon: 'italic', label: 'blocks.richText.italic' },
  { format: 'underline', icon: 'underline', label: 'blocks.richText.underline' },
];

/**
 * Keyboard: the editor is a multi-line text box (Ctrl/Cmd+B, I, U format; Ctrl/Cmd+Z undoes);
 * Tab leaves it. The toolbar's buttons toggle bold, italic and underline (`aria-pressed`) and
 * insert lists. ARIA: `role="textbox"`, `aria-multiline`, named by the field's label.
 */
export function RichTextEditor({ aria, value, onChange, onBlur, disabled, testId }: RichTextEditorProps): ReactNode {
  const t = useT();
  const root = useRef<HTMLDivElement>(null);
  const [editor] = useState(() =>
    createEditor({
      namespace: 'kn-rich-text',
      theme: THEME,
      nodes: [HeadingNode, QuoteNode, ListNode, ListItemNode, LinkNode],
      onError: (error) => console.error(error),
    }),
  );
  const [formats, setFormats] = useState<ReadonlySet<TextFormatType>>(new Set());
  /** The document the editor last held, as JSON: a value equal to it is the editor's own echo. */
  const current = useRef<string | null>(null);
  const changed = useRef(onChange);
  changed.current = onChange;

  useEffect(() => {
    editor.setRootElement(root.current);
    const stop = mergeRegister(
      registerRichText(editor),
      registerList(editor),
      registerHistory(editor, createEmptyHistoryState(), 300),
      editor.registerCommand(
        PASTE_COMMAND,
        (event) => {
          const html = 'clipboardData' in event ? event.clipboardData?.getData('text/html') : undefined;
          if (html === undefined || html === '') {
            return false;
          }
          event.preventDefault();
          return $pasteDocument(editor, importHtml(html));
        },
        COMMAND_PRIORITY_HIGH,
      ),
      editor.registerUpdateListener(({ editorState, dirtyElements, dirtyLeaves, tags }) => {
        editorState.read(() => {
          const selection = $getSelection();
          setFormats(
            new Set(
              $isRangeSelection(selection) ? FORMATS.map((f) => f.format).filter((f) => selection.hasFormat(f)) : [],
            ),
          );
          if (dirtyElements.size === 0 && dirtyLeaves.size === 0) {
            return;
          }
          const document = $exportDocument();
          const json = JSON.stringify(document);
          if (json === current.current) {
            return;
          }
          current.current = json;
          if (!tags.has(IMPORT)) {
            changed.current(document);
          }
        });
      }),
    );
    return () => {
      stop();
      editor.setRootElement(null);
    };
  }, [editor]);

  useEffect(() => {
    const document = canonicalize(value);
    const json = JSON.stringify(document);
    if (json === current.current) {
      return;
    }
    current.current = json;
    editor.update(() => $importDocument(document), { tag: IMPORT });
  }, [editor, value]);

  useEffect(() => {
    editor.setEditable(!disabled);
  }, [editor, disabled]);

  function leave(event: FocusEvent<HTMLElement>): void {
    if (!event.currentTarget.contains(event.relatedTarget as Node | null)) {
      onBlur?.();
    }
  }

  return (
    // biome-ignore lint/a11y/noStaticElementInteractions: blur from the editor or its toolbar, reported once focus leaves both
    <div
      onBlur={leave}
      className={cn(
        'flex flex-col rounded-md border border-border bg-surface focus-within:outline-2 focus-within:outline-ring',
        disabled && 'opacity-50',
      )}
    >
      <div
        role="toolbar"
        aria-label={t('blocks.richText.toolbar')}
        aria-controls={aria.id}
        className="flex gap-1 border-border border-b p-1"
      >
        {FORMATS.map(({ format, icon, label }) => (
          <button
            key={format}
            type="button"
            aria-label={t(label)}
            aria-pressed={formats.has(format)}
            disabled={disabled}
            onMouseDown={(event) => event.preventDefault()}
            onClick={() => editor.dispatchCommand(FORMAT_TEXT_COMMAND, format)}
            className="inline-flex size-8 items-center justify-center rounded text-fg hover:bg-accent focus-visible:outline-2 focus-visible:outline-ring disabled:opacity-50 aria-pressed:bg-accent"
          >
            <Icon name={icon} className="size-4" />
          </button>
        ))}
        <button
          type="button"
          aria-label={t('blocks.richText.bulletList')}
          disabled={disabled}
          onMouseDown={(event) => event.preventDefault()}
          onClick={() => editor.dispatchCommand(INSERT_UNORDERED_LIST_COMMAND, undefined)}
          className="inline-flex size-8 items-center justify-center rounded text-fg hover:bg-accent focus-visible:outline-2 focus-visible:outline-ring disabled:opacity-50"
        >
          <Icon name="list" className="size-4" />
        </button>
        <button
          type="button"
          aria-label={t('blocks.richText.numberedList')}
          disabled={disabled}
          onMouseDown={(event) => event.preventDefault()}
          onClick={() => editor.dispatchCommand(INSERT_ORDERED_LIST_COMMAND, undefined)}
          className="inline-flex size-8 items-center justify-center rounded text-fg hover:bg-accent focus-visible:outline-2 focus-visible:outline-ring disabled:opacity-50"
        >
          <Icon name="list-ordered" className="size-4" />
        </button>
      </div>
      {/* biome-ignore lint/a11y/useSemanticElements: Lexical's contenteditable root; a textarea cannot hold rich text */}
      {/* biome-ignore lint/a11y/useFocusableInteractive: Lexical makes the root contenteditable, which is focusable */}
      <div
        ref={root}
        id={aria.id}
        data-testid={testId}
        role="textbox"
        aria-multiline="true"
        aria-labelledby={`${aria.id}-label`}
        aria-describedby={aria['aria-describedby']}
        aria-invalid={aria['aria-invalid']}
        aria-required={aria['aria-required']}
        aria-disabled={disabled || undefined}
        // Lexical reads the attribute; it does not set it.
        contentEditable={!disabled}
        suppressContentEditableWarning
        className={cn('min-h-24 px-3 py-2 text-fg text-sm outline-none', CONTENT)}
      />
    </div>
  );
}
