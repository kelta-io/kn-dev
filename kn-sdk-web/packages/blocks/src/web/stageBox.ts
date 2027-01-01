// A node's rectangle on the stage (spec p2/35 R29). The runtime draws every node inside a
// `display: contents` wrapper, which has no box of its own: it measures as an empty rectangle at
// the window's corner. A node's box is therefore the box around what its wrapper draws.
import type { Box } from '../design/stageDrop.ts';

const empty = (box: Box): boolean => box.right - box.left <= 0 && box.bottom - box.top <= 0;

function around(boxes: readonly Box[]): Box | null {
  const [first, ...rest] = boxes;
  return first === undefined
    ? null
    : rest.reduce<Box>(
        (all, box) => ({
          left: Math.min(all.left, box.left),
          top: Math.min(all.top, box.top),
          right: Math.max(all.right, box.right),
          bottom: Math.max(all.bottom, box.bottom),
        }),
        first,
      );
}

/** The box a DOM node draws, in window coordinates; null when it draws nothing. */
export function drawnBox(node: Node): Box | null {
  if (node instanceof Element) {
    const own = node.getBoundingClientRect();
    return empty(own)
      ? around([...node.childNodes].map(drawnBox).filter((box) => box !== null))
      : { left: own.left, top: own.top, right: own.right, bottom: own.bottom };
  }
  if (node.nodeType !== Node.TEXT_NODE) {
    return null;
  }
  const range = document.createRange();
  range.selectNodeContents(node);
  const text = range.getBoundingClientRect();
  return empty(text) ? null : { left: text.left, top: text.top, right: text.right, bottom: text.bottom };
}
