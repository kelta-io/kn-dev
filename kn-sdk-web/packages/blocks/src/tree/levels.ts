/**
 * A tree's levels (kn-dev spec p2/42 C2): the `levels` member of a `ui-hierarchies` row, as
 * kn-protocol's `ui-hierarchy-levels.v1` defines it. Pure helpers over them: which levels a child
 * list holds and which levels are leaves.
 */
import type { RelativeValue } from '../relative.ts';
import { ROOT } from './model.ts';

export interface TreeLevelFilter {
  readonly field: string;
  readonly op: string;
  /** A literal (a `$` string too), or a relative value bound for the reader (kn-dev spec p8/18 R13). */
  readonly value?: string | number | boolean | RelativeValue | undefined;
}

export interface TreeLevel {
  readonly key: string;
  readonly collection: string;
  readonly parent?: { readonly level: string; readonly field: string } | undefined;
  readonly recursive?: string | undefined;
  readonly label: string;
  readonly searchFields?: readonly string[] | undefined;
  readonly sort?: string | undefined;
  readonly filter?: readonly TreeLevelFilter[] | undefined;
  readonly icon?: string | undefined;
  readonly badge?: string | undefined;
  readonly status?: string | undefined;
  readonly open?: string | undefined;
}

/** The level a node key names (`<level>/<id>`), or undefined for the root. */
export function levelOfKey(key: string): string | undefined {
  const slash = key.indexOf('/');
  return slash > 0 ? key.slice(0, slash) : undefined;
}

export function idOfKey(key: string): string {
  return key.slice(key.indexOf('/') + 1);
}

/**
 * The reads a child list under `parent` makes, one per level its nodes come from: the root level
 * (its roots when it recurses), a later level tied to the parent's level, and the parent's own
 * level when it recurses. `field` and `value` are the tie; `isnull` for a recursive root.
 */
export interface LevelRead {
  readonly level: TreeLevel;
  readonly field: string | null;
  readonly value: string | null;
  /** The recursive lookup must be empty: the level's roots (under the parent node, if any). */
  readonly rootsOf: string | null;
}

export function listReads(levels: readonly TreeLevel[], parent: string): LevelRead[] {
  const first = levels[0];
  if (parent === ROOT) {
    return first === undefined ? [] : [{ level: first, field: null, value: null, rootsOf: first.recursive ?? null }];
  }
  const parentLevel = levelOfKey(parent);
  const id = idOfKey(parent);
  const reads: LevelRead[] = [];
  for (const level of levels) {
    if (level.key === parentLevel && level.recursive !== undefined) {
      reads.push({ level, field: level.recursive, value: id, rootsOf: null });
    }
    if (level.parent !== undefined && level.parent.level === parentLevel) {
      reads.push({ level, field: level.parent.field, value: id, rootsOf: level.recursive ?? null });
    }
  }
  return reads;
}

/** A level holds no children: it does not recurse and no later level names it. */
export function isLeafLevel(levels: readonly TreeLevel[], key: string): boolean {
  const level = levels.find((each) => each.key === key);
  return level?.recursive === undefined && !levels.some((each) => each.parent?.level === key);
}

/** The levels whose nodes a list under `parent` can hold. */
export function levelsUnder(levels: readonly TreeLevel[], parent: string): TreeLevel[] {
  return listReads(levels, parent).map((read) => read.level);
}
