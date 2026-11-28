// The web host's HTML document for the rich-text editor's import (kn-dev spec ops/ui-portability
// R16, R17): a browser global, so it sits in the web host folder, outside the guarded logic
// modules. The parse and the rules stay in `../html.ts`.
import { BLOCK, EDITABLE, type HtmlNode, parseHtml, safeHref } from '../html.ts';

/**
 * A detached document holding `html` as elements built one by one (`createElement`,
 * `createTextNode`; no HTML sink), for the editor's import. Only the editable elements are kept,
 * and of the attributes only a safe `href` on a link.
 */
export function htmlDocument(html: string): Document {
  const doc = document.implementation.createHTMLDocument('');
  const append = (parent: Node, nodes: readonly HtmlNode[]): void => {
    for (const node of nodes) {
      if (node.kind === 'text') {
        parent.appendChild(doc.createTextNode(node.text));
      } else if (EDITABLE.has(node.tag)) {
        const element = doc.createElement(node.tag);
        const href = node.tag === 'a' ? safeHref(node.attributes.href ?? '') : null;
        if (href !== null) {
          element.setAttribute('href', href);
        }
        parent.appendChild(element);
        append(element, node.children);
      } else if (
        BLOCK.has(node.tag) &&
        !node.children.some((child) => child.kind === 'element' && BLOCK.has(child.tag))
      ) {
        // A block of text (`div`, `section`, …) is a paragraph; one holding blocks is unwrapped.
        const paragraph = doc.createElement('p');
        parent.appendChild(paragraph);
        append(paragraph, node.children);
      } else {
        append(parent, node.children);
      }
    }
  };
  append(doc.body, parseHtml(html));
  return doc;
}
