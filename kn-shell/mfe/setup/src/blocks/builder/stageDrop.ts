// Where a drag over the stage would land (spec p2/35 R31). Pure: the boxes are the stage's nodes as
// measured from the page, relative to the stage, and `slots` says which slots a node's component
// has, so nothing here reads the DOM or the catalog.

import type { ViewDefinition } from '@kn/sdk';
import { type BuilderNode, type Place, walk } from './model.ts';

export interface Box {
  readonly left: number;
  readonly top: number;
  readonly right: number;
  readonly bottom: number;
}

export interface Point {
  readonly x: number;
  readonly y: number;
}

/** A node's rectangle on the stage. */
export interface StageBox extends Box {
  readonly id: string;
}

/** Where a drag would land: the place, the line to draw, and the slot's box when it is into a node. */
export interface DropTarget {
  readonly place: Place;
  readonly line: Box;
  readonly into: string | null;
}

/** How near a container's own edge still counts as beside it, not into it. */
export const EDGE = 12;

const inside = (box: Box, point: Point): boolean =>
  point.x >= box.left && point.x <= box.right && point.y >= box.top && point.y <= box.bottom;

const area = (box: Box): number => (box.right - box.left) * (box.bottom - box.top);

/** A horizontal line at `y` across `across`. */
const lineAt = (across: Box, y: number): Box => ({ left: across.left, right: across.right, top: y, bottom: y });

/**
 * The target for a pointer over the stage. `slotsOf` names a node's slots in order (empty for a
 * block with none). A pointer over a block with slots goes into its first slot, at the index its
 * children's midpoints give; over a leaf, or near a block's edge, it goes before or after that node;
 * over no node it goes among the root's.
 */
export function dropTarget(
  point: Point,
  boxes: readonly StageBox[],
  definition: ViewDefinition,
  slotsOf: (node: BuilderNode) => readonly string[],
  stage: Box,
): DropTarget {
  const byId = new Map(boxes.map((box) => [box.id, box]));
  const entries = [...walk(definition)].filter((entry) => byId.has(entry.node.id));
  const hit = entries
    .filter((entry) => inside(byId.get(entry.node.id) as Box, point))
    .sort((a, b) => area(byId.get(a.node.id) as Box) - area(byId.get(b.node.id) as Box))[0];

  const among = (parent: string | null, slot: string | null, across: Box): DropTarget => {
    const siblings = entries.filter((entry) => entry.parent === parent && entry.slot === slot);
    const before = siblings.filter((entry) => {
      const box = byId.get(entry.node.id) as Box;
      return point.y > (box.top + box.bottom) / 2;
    }).length;
    const place = { parent, slot, index: before };
    const next = siblings[before];
    const last = siblings.at(-1);
    const y = next
      ? (byId.get(next.node.id) as Box).top
      : last
        ? (byId.get(last.node.id) as Box).bottom
        : across.top + EDGE;
    return { place, line: lineAt(across, y), into: parent };
  };

  if (hit === undefined) {
    return among(null, null, stage);
  }
  const box = byId.get(hit.node.id) as Box;
  const [first] = slotsOf(hit.node);
  const nearEdge = point.y - box.top < EDGE || box.bottom - point.y < EDGE;
  if (first !== undefined && !nearEdge) {
    return among(hit.node.id, first, box);
  }
  const after = point.y > (box.top + box.bottom) / 2;
  return {
    place: { parent: hit.parent, slot: hit.slot, index: hit.index + (after ? 1 : 0) },
    line: lineAt(box, after ? box.bottom : box.top),
    into: hit.parent,
  };
}
