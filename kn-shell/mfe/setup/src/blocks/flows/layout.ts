// The canvas positions (kn-dev spec p3/13 C5, R2): kn-protocol `flow-layout.v1`, positions keyed
// by state pointer. A state with a stored position is drawn there; the others are placed by dagre's
// automatic layout. A save writes positions of existing states only.
import { layout as dagreLayout, Graph } from '@dagrejs/dagre';
import {
  isObject,
  type Json,
  type Machine,
  type MachinePath,
  type Positions,
  statePointer,
  statePointers,
  transitions,
} from './document.ts';

export const NODE_WIDTH = 180;
export const NODE_HEIGHT = 56;
const LIMIT = 1_000_000;
const MAX_POSITIONS = 2000;

export interface FlowLayout {
  readonly version: 1;
  readonly positions: Positions;
}

const finite = (value: unknown): value is number =>
  typeof value === 'number' && Number.isFinite(value) && Math.abs(value) <= LIMIT;

/** The positions of a stored `layout`, read leniently: anything outside the schema is dropped. */
export function positionsOf(layout: Json): Positions {
  if (!isObject(layout) || !isObject(layout.positions)) {
    return {};
  }
  return Object.fromEntries(
    Object.entries(layout.positions).flatMap(([key, value]) =>
      isObject(value) && finite(value.x) && finite(value.y) ? [[key, { x: value.x, y: value.y }]] : [],
    ),
  );
}

const clamp = (value: number): number => Math.round(Math.max(-LIMIT, Math.min(LIMIT, value)));

/** What a save writes (C5): positions of existing states only, within the schema's limits. */
export function layoutForSave(definition: Json, positions: Positions): FlowLayout {
  const existing = statePointers(definition);
  const kept = Object.entries(positions)
    .filter(([key]) => existing.has(key))
    .slice(0, MAX_POSITIONS)
    .map(([key, { x, y }]) => [key, { x: clamp(x), y: clamp(y) }] as const);
  return { version: 1, positions: Object.fromEntries(kept) };
}

/**
 * Every state of the machine at `path` with a position: its stored one, else dagre's (R2). Placed
 * states keep theirs; dagre's coordinates for the others are shifted to sit right of them.
 */
export function placeMachine(
  machine: Machine,
  path: MachinePath,
  positions: Positions,
): Readonly<Record<string, { x: number; y: number }>> {
  const names = Object.keys(machine.states);
  const placed: Record<string, { x: number; y: number }> = {};
  const missing: string[] = [];
  for (const name of names) {
    const position = positions[statePointer(path, name)];
    if (position === undefined) {
      missing.push(name);
    } else {
      placed[name] = position;
    }
  }
  if (missing.length === 0) {
    return placed;
  }
  const graph = new Graph();
  graph.setGraph({ rankdir: 'TB', nodesep: 40, ranksep: 60 });
  graph.setDefaultEdgeLabel(() => ({}));
  for (const name of names) {
    graph.setNode(name, { width: NODE_WIDTH, height: NODE_HEIGHT });
  }
  for (const transition of transitions(machine)) {
    if (graph.hasNode(transition.to)) {
      graph.setEdge(transition.from, transition.to);
    }
  }
  dagreLayout(graph);
  const shift =
    Object.keys(placed).length === 0 ? 0 : Math.max(...Object.values(placed).map(({ x }) => x)) + NODE_WIDTH + 80;
  for (const name of missing) {
    const node = graph.node(name);
    placed[name] = {
      x: Math.round((node?.x ?? 0) - NODE_WIDTH / 2 + shift),
      y: Math.round((node?.y ?? 0) - NODE_HEIGHT / 2),
    };
  }
  return placed;
}

/** Where a state added after `after` goes: below it, else below everything (C20). */
export function positionAfter(
  placed: Readonly<Record<string, { x: number; y: number }>>,
  after: string | undefined,
): { x: number; y: number } {
  const anchor = after === undefined ? undefined : placed[after];
  if (anchor !== undefined) {
    return { x: anchor.x, y: anchor.y + NODE_HEIGHT + 60 };
  }
  const bottom = Object.values(placed).reduce((max, { y }) => Math.max(max, y), -NODE_HEIGHT - 60);
  return { x: 0, y: bottom + NODE_HEIGHT + 60 };
}
