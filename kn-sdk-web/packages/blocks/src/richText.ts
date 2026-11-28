/**
 * Rich text as a portable document (kn-dev spec ops/ui-portability R25–R32): the TS mirror of
 * kn-core's `kn-rich-text` until W3's WASM core replaces it. A `RICH_TEXT` value is a
 * `rich-text.v1` document (`kn-protocol/schemas/ui/rich-text.v1.schema.json`); this module
 * imports HTML into it (a paste), puts it in canonical form and gives its text. It runs the shared
 * vectors (`rich-text-vectors.json`) with the Rust crate, so the two cannot drift. Pure: no
 * browser global, nothing inserted as HTML.
 */

import { type HtmlNode, parseHtml } from './html.ts';

export type RichTextMark = 'bold' | 'code' | 'italic' | 'strike' | 'underline';

export interface RichTextText {
  readonly type: 'text';
  readonly text: string;
  /** Sorted and unique; absent when empty in the canonical form. */
  readonly marks?: readonly RichTextMark[];
}

export interface RichTextLink {
  readonly type: 'link';
  readonly href: string;
  readonly children: readonly RichTextText[];
}

export interface RichTextBreak {
  readonly type: 'break';
}

export type RichTextInline = RichTextText | RichTextLink | RichTextBreak;

export interface RichTextParagraph {
  readonly type: 'paragraph';
  readonly children: readonly RichTextInline[];
}

export interface RichTextHeading {
  readonly type: 'heading';
  readonly level: 1 | 2 | 3;
  readonly children: readonly RichTextInline[];
}

export interface RichTextQuote {
  readonly type: 'quote';
  readonly children: readonly RichTextParagraph[];
}

export interface RichTextItem {
  readonly children: readonly RichTextBlock[];
}

export interface RichTextList {
  readonly type: 'list';
  readonly ordered: boolean;
  readonly items: readonly RichTextItem[];
}

export type RichTextBlock = RichTextParagraph | RichTextHeading | RichTextQuote | RichTextList;

export interface RichTextDocument {
  readonly type: 'doc';
  readonly version: 1;
  readonly children: readonly RichTextBlock[];
}

/** The marks, in their sort order. */
export const MARKS: readonly RichTextMark[] = ['bold', 'code', 'italic', 'strike', 'underline'];

/** The deepest a list nests. */
export const MAX_LIST_DEPTH = 4;

/** The longest `href`, in characters. */
export const MAX_HREF_CHARS = 2048;

/** The empty document. */
export const EMPTY_DOCUMENT: RichTextDocument = { type: 'doc', version: 1, children: [] };

/**
 * An `http(s)` URL with a host and no userinfo, or a `mailto:` or `tel:` URL; lower-case scheme,
 * no control character or space, at most 2048 characters.
 */
export function hrefIsValid(href: string): boolean {
  const chars = [...href];
  if (chars.length > MAX_HREF_CHARS || chars.some((c) => (c.codePointAt(0) ?? 0) <= 0x20 || c === '\u007f')) {
    return false;
  }
  const rest = href.startsWith('https://') ? href.slice(8) : href.startsWith('http://') ? href.slice(7) : null;
  if (rest !== null) {
    const authority = rest.split(/[/?#]/)[0] ?? '';
    return authority !== '' && !authority.includes('@');
  }
  const target = href.startsWith('mailto:') ? href.slice(7) : href.startsWith('tel:') ? href.slice(4) : null;
  return target !== null && target !== '';
}

// --- check -------------------------------------------------------------------------------------

type Json = Readonly<Record<string, unknown>>;

function isObject(value: unknown): value is Json {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

function only(value: Json, members: readonly string[]): boolean {
  return Object.keys(value).every((key) => members.includes(key));
}

function isText(value: unknown): boolean {
  if (!isObject(value) || value.type !== 'text' || !only(value, ['type', 'text', 'marks'])) {
    return false;
  }
  if (typeof value.text !== 'string') {
    return false;
  }
  if (value.marks === undefined) {
    return true;
  }
  return (
    Array.isArray(value.marks) &&
    value.marks.every((m) => MARKS.includes(m as RichTextMark)) &&
    new Set(value.marks).size === value.marks.length
  );
}

function isInline(value: unknown): boolean {
  if (!isObject(value)) {
    return false;
  }
  switch (value.type) {
    case 'text':
      return isText(value);
    case 'link':
      return (
        only(value, ['type', 'href', 'children']) &&
        typeof value.href === 'string' &&
        hrefIsValid(value.href) &&
        Array.isArray(value.children) &&
        value.children.every(isText)
      );
    case 'break':
      return only(value, ['type']);
    default:
      return false;
  }
}

function isParagraph(value: unknown): boolean {
  return (
    isObject(value) &&
    value.type === 'paragraph' &&
    only(value, ['type', 'children']) &&
    Array.isArray(value.children) &&
    value.children.every(isInline)
  );
}

function isBlock(value: unknown, depth: number): boolean {
  if (!isObject(value)) {
    return false;
  }
  switch (value.type) {
    case 'paragraph':
      return isParagraph(value);
    case 'heading':
      return (
        only(value, ['type', 'level', 'children']) &&
        (value.level === 1 || value.level === 2 || value.level === 3) &&
        Array.isArray(value.children) &&
        value.children.every(isInline)
      );
    case 'quote':
      return only(value, ['type', 'children']) && Array.isArray(value.children) && value.children.every(isParagraph);
    case 'list':
      return (
        depth <= MAX_LIST_DEPTH &&
        only(value, ['type', 'ordered', 'items']) &&
        typeof value.ordered === 'boolean' &&
        Array.isArray(value.items) &&
        value.items.length > 0 &&
        value.items.every(
          (item) =>
            isObject(item) &&
            only(item, ['children']) &&
            Array.isArray(item.children) &&
            item.children.every((child) => isBlock(child, depth + 1)),
        )
      );
    default:
      return false;
  }
}

/** Whether `value` is a `rich-text.v1` document (the server's check, without its pointer). */
export function isRichTextDocument(value: unknown): value is RichTextDocument {
  return (
    isObject(value) &&
    value.type === 'doc' &&
    only(value, ['type', 'version', 'children']) &&
    value.version === 1 &&
    Array.isArray(value.children) &&
    value.children.every((child) => isBlock(child, 1))
  );
}

// --- canonical form ----------------------------------------------------------------------------

function sortedMarks(marks: readonly RichTextMark[] | undefined): readonly RichTextMark[] {
  return MARKS.filter((mark) => marks?.includes(mark));
}

function text(value: string, marks: readonly RichTextMark[]): RichTextText {
  return marks.length === 0 ? { type: 'text', text: value } : { type: 'text', text: value, marks };
}

function sameMarks(a: RichTextText, b: RichTextText): boolean {
  return sortedMarks(a.marks).join() === sortedMarks(b.marks).join();
}

function texts(children: readonly RichTextText[]): RichTextText[] {
  const out: RichTextText[] = [];
  for (const child of children) {
    if (child.text === '') {
      continue;
    }
    const last = out.at(-1);
    if (last !== undefined && sameMarks(last, child)) {
      out[out.length - 1] = text(last.text + child.text, sortedMarks(last.marks));
    } else {
      out.push(text(child.text, sortedMarks(child.marks)));
    }
  }
  return out;
}

function inlines(children: readonly RichTextInline[]): RichTextInline[] {
  const out: RichTextInline[] = [];
  for (const child of children) {
    const last = out.at(-1);
    if (child.type === 'text') {
      if (child.text === '') {
        continue;
      }
      if (last?.type === 'text' && sameMarks(last, child)) {
        out[out.length - 1] = text(last.text + child.text, sortedMarks(last.marks));
      } else {
        out.push(text(child.text, sortedMarks(child.marks)));
      }
    } else if (child.type === 'link') {
      const linked = texts(child.children);
      if (linked.length === 0) {
        continue;
      }
      if (last?.type === 'link' && last.href === child.href) {
        out[out.length - 1] = { type: 'link', href: last.href, children: texts([...last.children, ...linked]) };
      } else {
        out.push({ type: 'link', href: child.href, children: linked });
      }
    } else {
      out.push({ type: 'break' });
    }
  }
  return out;
}

function block(value: RichTextBlock): RichTextBlock {
  switch (value.type) {
    case 'paragraph':
      return { type: 'paragraph', children: inlines(value.children) };
    case 'heading':
      return { type: 'heading', level: value.level, children: inlines(value.children) };
    case 'quote':
      return {
        type: 'quote',
        children: value.children.map((p) => ({ type: 'paragraph', children: inlines(p.children) })),
      };
    case 'list':
      return {
        type: 'list',
        ordered: value.ordered,
        items: value.items.map((item) => ({ children: item.children.map(block) })),
      };
  }
}

/**
 * The canonical form (R26): adjacent texts with equal marks merged, empty texts dropped, marks
 * sorted, adjacent links to one `href` merged, links without text dropped, no empty paragraph at
 * the end of the document.
 */
export function canonicalize(document: RichTextDocument): RichTextDocument {
  const children = document.children.map(block);
  while (true) {
    const last = children.at(-1);
    if (last?.type === 'paragraph' && last.children.length === 0) {
      children.pop();
    } else {
      break;
    }
  }
  return { type: 'doc', version: 1, children };
}

// --- import ------------------------------------------------------------------------------------

/** Elements that end the paragraph before and after them (kn-rich-text's `BLOCK`). */
const BLOCK = new Set([
  'address',
  'article',
  'aside',
  'blockquote',
  'center',
  'dd',
  'details',
  'div',
  'dl',
  'dt',
  'fieldset',
  'figcaption',
  'figure',
  'footer',
  'form',
  'header',
  'hr',
  'li',
  'main',
  'nav',
  'ol',
  'p',
  'pre',
  'section',
  'summary',
  'table',
  'tbody',
  'td',
  'th',
  'thead',
  'tr',
  'ul',
]);

const MARK_OF: Readonly<Record<string, RichTextMark>> = {
  strong: 'bold',
  b: 'bold',
  em: 'italic',
  i: 'italic',
  u: 'underline',
  s: 'strike',
  del: 'strike',
  strike: 'strike',
  code: 'code',
};

const HTML_SPACE = /^[ \t\n\r\f]*$/;

/** An `a`'s `href` as the document takes it: trimmed of HTML white space, its scheme lower-cased. */
function linkTarget(href: string | undefined): string | null {
  if (href === undefined) {
    return null;
  }
  const trimmed = href.replace(/^[ \t\n\r\f]+|[ \t\n\r\f]+$/g, '');
  const colon = trimmed.indexOf(':');
  const target =
    colon === -1 ? trimmed : trimmed.slice(0, colon).replace(/[A-Z]/g, (c) => c.toLowerCase()) + trimmed.slice(colon);
  return hrefIsValid(target) ? target : null;
}

interface Context {
  readonly marks: readonly RichTextMark[];
  readonly href: string | null;
  /** How many lists enclose the content. */
  readonly depth: number;
}

type Atom =
  | {
      readonly kind: 'text';
      readonly text: string;
      readonly marks: readonly RichTextMark[];
      readonly href: string | null;
    }
  | { readonly kind: 'break' };

type Pending =
  | { readonly kind: 'implicit' }
  | { readonly kind: 'paragraph' }
  | { readonly kind: 'heading'; readonly level: 1 | 2 | 3 };

function buildInlines(atoms: readonly Atom[]): RichTextInline[] {
  const out: RichTextInline[] = [];
  for (const atom of atoms) {
    if (atom.kind === 'break') {
      out.push({ type: 'break' });
    } else if (atom.href === null) {
      out.push(text(atom.text, atom.marks));
    } else {
      const last = out.at(-1);
      const child = text(atom.text, atom.marks);
      if (last?.type === 'link' && last.href === atom.href) {
        out[out.length - 1] = { type: 'link', href: last.href, children: [...last.children, child] };
      } else {
        out.push({ type: 'link', href: atom.href, children: [child] });
      }
    }
  }
  return inlines(out);
}

class Builder {
  readonly blocks: RichTextBlock[] = [];
  private atoms: Atom[] = [];
  private pending: Pending = { kind: 'implicit' };

  flush(): void {
    const atoms = this.atoms;
    const pending = this.pending;
    this.atoms = [];
    this.pending = { kind: 'implicit' };
    if (pending.kind === 'implicit') {
      if (atoms.some((a) => a.kind === 'break' || !HTML_SPACE.test(a.text))) {
        this.blocks.push({ type: 'paragraph', children: buildInlines(atoms) });
      }
    } else if (pending.kind === 'paragraph') {
      this.blocks.push({ type: 'paragraph', children: buildInlines(atoms) });
    } else {
      this.blocks.push({ type: 'heading', level: pending.level, children: buildInlines(atoms) });
    }
  }

  private gathered(pending: Pending, children: readonly HtmlNode[], context: Context): void {
    this.flush();
    this.pending = pending;
    this.walk(children, context);
    this.flush();
  }

  walk(nodes: readonly HtmlNode[], context: Context): void {
    for (const node of nodes) {
      if (node.kind === 'text') {
        this.atoms.push({ kind: 'text', text: node.text, marks: context.marks, href: context.href });
        continue;
      }
      const { tag, children } = node;
      switch (tag) {
        case 'br':
          this.atoms.push({ kind: 'break' });
          break;
        case 'p':
          this.gathered({ kind: 'paragraph' }, children, context);
          break;
        case 'h1':
          this.gathered({ kind: 'heading', level: 1 }, children, context);
          break;
        case 'h2':
          this.gathered({ kind: 'heading', level: 2 }, children, context);
          break;
        case 'h3':
        case 'h4':
        case 'h5':
        case 'h6':
          this.gathered({ kind: 'heading', level: 3 }, children, context);
          break;
        case 'blockquote': {
          this.flush();
          const inner = new Builder();
          inner.walk(children, context);
          inner.flush();
          this.blocks.push({ type: 'quote', children: paragraphs(inner.blocks) });
          break;
        }
        case 'ul':
        case 'ol': {
          this.flush();
          const inner: Context = { ...context, depth: context.depth + 1 };
          const listItems = items(children, inner);
          if (inner.depth > MAX_LIST_DEPTH) {
            this.blocks.push(...listItems.flat());
          } else if (listItems.length > 0) {
            this.blocks.push({ type: 'list', ordered: tag === 'ol', items: listItems.map((c) => ({ children: c })) });
          }
          break;
        }
        case 'a':
          this.walk(children, { ...context, href: linkTarget(node.attributes.href) });
          break;
        default: {
          const mark = MARK_OF[tag];
          if (mark !== undefined) {
            this.walk(children, { ...context, marks: sortedMarks([...context.marks, mark]) });
          } else if (BLOCK.has(tag)) {
            this.flush();
            this.walk(children, context);
            this.flush();
          } else {
            this.walk(children, context);
          }
        }
      }
    }
  }
}

/** A list's items: each `li`, and each run of other content that gives a block. */
function items(children: readonly HtmlNode[], context: Context): RichTextBlock[][] {
  const out: RichTextBlock[][] = [];
  let stray = new Builder();
  const endStray = (): void => {
    stray.flush();
    if (stray.blocks.length > 0) {
      out.push(stray.blocks);
    }
    stray = new Builder();
  };
  for (const node of children) {
    if (node.kind === 'element' && node.tag === 'li') {
      endStray();
      const item = new Builder();
      item.walk(node.children, context);
      item.flush();
      out.push(item.blocks);
    } else {
      stray.walk([node], context);
    }
  }
  endStray();
  return out;
}

/** Blocks as a quote's paragraphs. */
function paragraphs(blocks: readonly RichTextBlock[]): RichTextParagraph[] {
  const out: RichTextParagraph[] = [];
  for (const b of blocks) {
    if (b.type === 'paragraph' || b.type === 'heading') {
      out.push({ type: 'paragraph', children: b.children });
    } else if (b.type === 'quote') {
      out.push(...b.children);
    } else {
      for (const item of b.items) {
        out.push(...paragraphs(item.children));
      }
    }
  }
  return out;
}

/** HTML as a canonical document (R28); it never fails on markup. A paste goes through it. */
export function importHtml(html: string): RichTextDocument {
  const builder = new Builder();
  builder.walk(parseHtml(html), { marks: [], href: null, depth: 0 });
  builder.flush();
  return canonicalize({ type: 'doc', version: 1, children: builder.blocks });
}

// --- text --------------------------------------------------------------------------------------

function inlineText(children: readonly RichTextInline[]): string {
  return children
    .map((child) =>
      child.type === 'text' ? child.text : child.type === 'link' ? child.children.map((t) => t.text).join('') : '\n',
    )
    .join('');
}

function blockText(value: RichTextBlock, lines: string[]): void {
  switch (value.type) {
    case 'paragraph':
    case 'heading':
      lines.push(inlineText(value.children));
      break;
    case 'quote':
      lines.push(...value.children.map((p) => inlineText(p.children)));
      break;
    case 'list':
      for (const item of value.items) {
        for (const child of item.children) {
          blockText(child, lines);
        }
      }
  }
}

/**
 * The document's text (R29): each paragraph, heading, quote paragraph and list item block on its
 * own line, a break a line break, a link its text.
 */
export function toText(document: RichTextDocument): string {
  const lines: string[] = [];
  for (const child of document.children) {
    blockText(child, lines);
  }
  return lines.join('\n');
}

/** The text on one line, for a list cell: runs of white space become one space. */
export function oneLine(document: RichTextDocument): string {
  return toText(document).replace(/\s+/g, ' ').trim();
}

// --- served values -----------------------------------------------------------------------------

/**
 * A served or stored value as a document: a document in canonical form; a string (a value written
 * before the server's `rich-text-ast` step, R31) as its document's JSON or as HTML; anything else
 * the empty document.
 */
export function documentOf(value: unknown): RichTextDocument {
  if (isRichTextDocument(value)) {
    return canonicalize(value);
  }
  if (typeof value === 'string') {
    try {
      const parsed: unknown = JSON.parse(value);
      if (isRichTextDocument(parsed)) {
        return canonicalize(parsed);
      }
    } catch {
      // Not JSON: HTML.
    }
    return importHtml(value);
  }
  return EMPTY_DOCUMENT;
}

/** Whether the document holds no text and no break. */
export function isEmptyDocument(document: RichTextDocument): boolean {
  return toText(document).trim() === '';
}
