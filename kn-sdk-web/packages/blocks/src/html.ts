/**
 * An inert HTML reader: a string tokenizer, never the browser's parser. `DOMParser.parseFromString`,
 * `innerHTML` and `<template>` are Trusted Types sinks the shell's `default` policy refuses. HTML
 * reaches rich text only as an import (a pasted clipboard, a value written before rich-text.v1),
 * which `richText.ts`'s `importHtml` reads through {@link parseHtml} into a document (kn-dev spec
 * ops/ui-portability R28, R32): tags become a tree, entities are decoded, scripts, styles and
 * comments are dropped. Nothing it returns is ever inserted as HTML.
 */

export interface HtmlElement {
  readonly kind: 'element';
  /** Lowercase tag name. */
  readonly tag: string;
  readonly attributes: Readonly<Record<string, string>>;
  readonly children: HtmlNode[];
}

export interface HtmlText {
  readonly kind: 'text';
  readonly text: string;
}

export type HtmlNode = HtmlElement | HtmlText;

/** Elements without content. */
const VOID = new Set([
  'area',
  'base',
  'br',
  'col',
  'embed',
  'hr',
  'img',
  'input',
  'link',
  'meta',
  'param',
  'source',
  'track',
  'wbr',
]);

/** Elements whose content is not markup; it is dropped with them. */
const RAW = new Set(['script', 'style', 'textarea', 'title', 'noscript', 'iframe', 'template', 'xmp', 'noembed']);

const NAMED: Readonly<Record<string, string>> = {
  amp: '&',
  lt: '<',
  gt: '>',
  quot: '"',
  apos: "'",
  nbsp: ' ',
};

/** Decodes the named entities above and numeric references; any other `&…;` stays as written. */
export function decodeEntities(text: string): string {
  return text.replace(/&(#[0-9]{1,7}|#[xX][0-9a-fA-F]{1,6}|[a-zA-Z]+);/g, (whole, name: string) => {
    if (name.startsWith('#')) {
      const code = name[1] === 'x' || name[1] === 'X' ? Number.parseInt(name.slice(2), 16) : Number(name.slice(1));
      return code > 0 && code <= 0x10ffff && (code < 0xd800 || code > 0xdfff) ? String.fromCodePoint(code) : '�';
    }
    return NAMED[name.toLowerCase()] ?? whole;
  });
}

const TAG = /^<(\/?)([a-zA-Z][a-zA-Z0-9-]*)((?:[^>"']|"[^"]*"|'[^']*')*)>/;
const ATTRIBUTE = /([^\s"'<>/=]+)(?:\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s"'=<>`]+)))?/g;

function attributesOf(source: string): Record<string, string> {
  const attributes: Record<string, string> = {};
  for (const match of source.matchAll(ATTRIBUTE)) {
    const name = (match[1] ?? '').toLowerCase();
    if (name !== '' && !Object.hasOwn(attributes, name)) {
      attributes[name] = decodeEntities(match[2] ?? match[3] ?? match[4] ?? '');
    }
  }
  return attributes;
}

/** The deepest elements nest (kn-rich-text's `MAX_NESTING`): no input recurses without bound. */
export const MAX_NESTING = 128;

/** Where `</name` starts at or after `from`, ASCII case-insensitively (no index drift from `toLowerCase`). */
function rawEnd(html: string, from: number, name: string): number {
  const needle = `</${name}`;
  for (let at = html.indexOf('<', from); at !== -1; at = html.indexOf('<', at + 1)) {
    if (html.slice(at, at + needle.length).replace(/[A-Z]/g, (c) => c.toLowerCase()) === needle) {
      return at;
    }
  }
  return -1;
}

/**
 * Reads HTML into a tree. Unclosed elements close at the end; a stray closing tag is ignored;
 * a start tag while {@link MAX_NESTING} elements are open is ignored.
 */
export function parseHtml(html: string): HtmlNode[] {
  const root: HtmlNode[] = [];
  const stack: HtmlElement[] = [];
  const children = (): HtmlNode[] => stack[stack.length - 1]?.children ?? root;
  let text = '';
  const flush = (): void => {
    if (text !== '') {
      children().push({ kind: 'text', text: decodeEntities(text) });
      text = '';
    }
  };
  let at = 0;
  while (at < html.length) {
    const open = html.indexOf('<', at);
    if (open === -1) {
      text += html.slice(at);
      break;
    }
    text += html.slice(at, open);
    const rest = html.slice(open);
    if (rest.startsWith('<!--')) {
      const end = html.indexOf('-->', open + 4);
      at = end === -1 ? html.length : end + 3;
      continue;
    }
    if (rest.startsWith('<!') || rest.startsWith('<?')) {
      const end = html.indexOf('>', open);
      at = end === -1 ? html.length : end + 1;
      continue;
    }
    const tag = TAG.exec(rest);
    if (tag === null) {
      // A `<` that starts no tag is text.
      text += '<';
      at = open + 1;
      continue;
    }
    flush();
    at = open + tag[0].length;
    const name = (tag[2] ?? '').toLowerCase();
    if (tag[1] === '/') {
      const index = stack.map((element) => element.tag).lastIndexOf(name);
      if (index !== -1) {
        stack.length = index;
      }
      continue;
    }
    if (RAW.has(name)) {
      const close = rawEnd(html, at, name);
      const end = close === -1 ? -1 : html.indexOf('>', close);
      at = end === -1 ? html.length : end + 1;
      continue;
    }
    const element: HtmlElement = { kind: 'element', tag: name, attributes: attributesOf(tag[3] ?? ''), children: [] };
    if (VOID.has(name) || (tag[3] ?? '').trimEnd().endsWith('/')) {
      children().push(element);
    } else if (stack.length < MAX_NESTING) {
      // Deeper than the bound, a start tag is ignored and its content joins its parent.
      children().push(element);
      stack.push(element);
    }
  }
  flush();
  return root;
}

/** Elements that start a new line in the text of a value. */
export const BLOCK = new Set([
  'address',
  'article',
  'aside',
  'blockquote',
  'div',
  'dl',
  'dt',
  'dd',
  'figure',
  'footer',
  'h1',
  'h2',
  'h3',
  'h4',
  'h5',
  'h6',
  'header',
  'hr',
  'li',
  'ol',
  'p',
  'pre',
  'section',
  'table',
  'tr',
  'ul',
]);

/**
 * A rich-text value's text without markup (spec p2/05 R17, D10): runs of white space become one
 * space, a block or a `<br>` starts a new line, blank lines collapse.
 */
export function htmlText(html: string): string {
  let out = '';
  const walk = (nodes: readonly HtmlNode[]): void => {
    for (const node of nodes) {
      if (node.kind === 'text') {
        // HTML white space only: a no-break space stays.
        out += node.text.replace(/[ \t\n\r\f]+/g, ' ');
      } else if (node.tag === 'br') {
        out += '\n';
      } else {
        const block = BLOCK.has(node.tag);
        if (block) {
          out += '\n';
        }
        walk(node.children);
        if (block) {
          out += '\n';
        }
      }
    }
  };
  walk(parseHtml(html));
  return out
    .split('\n')
    .map((line) => line.replace(/^ +| +$/g, ''))
    .join('\n')
    .replace(/\n{2,}/g, '\n')
    .replace(/^\n+|\n+$/g, '');
}

const LINK_PROTOCOLS = new Set(['http:', 'https:', 'mailto:', 'tel:']);

/** A link target the editor keeps: an absolute `http(s)`, `mailto` or `tel` URL. */
export function safeHref(value: string): string | null {
  try {
    const url = new URL(value.trim());
    return LINK_PROTOCOLS.has(url.protocol) ? url.href : null;
  } catch {
    return null;
  }
}
