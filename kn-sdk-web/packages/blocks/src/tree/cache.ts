/**
 * Which cached child lists a record change touches (kn-dev spec p2/42 R23): the lists that hold
 * the record, plus its new parent's when the change carries the lookup. Without the lookup (a
 * realtime frame carries only `{collection, recordId, op}`), every loaded list that can hold a
 * node of that collection. Never the whole tree.
 */
import { listReads, type TreeLevel } from './levels.ts';
import { nodeKey, ROOT, type TreeData } from './model.ts';

export interface RecordChange {
  readonly collection: string;
  readonly recordId: string;
  readonly op: 'CREATED' | 'UPDATED' | 'DELETED';
  /** The record's lookups after the change, by field name, when the source knows them. */
  readonly lookups?: Readonly<Record<string, string | null>> | undefined;
}

/** The parent keys whose lists to read again, in a stable order. */
export function affectedLists(levels: readonly TreeLevel[], data: TreeData, change: RecordChange): string[] {
  const out = new Set<string>();
  const ofCollection = levels.filter((level) => level.collection === change.collection);
  if (ofCollection.length === 0) {
    return [];
  }
  const loaded = [...data.children.keys()];
  if (change.lookups === undefined) {
    for (const parent of loaded) {
      if (listReads(levels, parent).some((read) => read.level.collection === change.collection)) {
        out.add(parent);
      }
    }
    return [...out];
  }
  const keys = new Set(ofCollection.map((level) => nodeKey(level.key, change.recordId)));
  for (const parent of loaded) {
    if (data.children.get(parent)?.nodes.some((key) => keys.has(key))) {
      out.add(parent);
    }
  }
  const lookups = change.lookups;
  for (const level of ofCollection) {
    const candidates: string[] = [];
    if (level.parent !== undefined && level.parent.field in lookups) {
      const value = lookups[level.parent.field];
      if (value !== null && value !== undefined && level.recursive === undefined) {
        candidates.push(nodeKey(level.parent.level, value));
      }
    }
    if (level.recursive !== undefined && level.recursive in lookups) {
      const value = lookups[level.recursive];
      if (value !== null && value !== undefined) {
        candidates.push(nodeKey(level.key, value));
      } else if (level.parent === undefined) {
        candidates.push(ROOT);
      } else {
        const tie = lookups[level.parent.field];
        if (tie !== null && tie !== undefined) {
          candidates.push(nodeKey(level.parent.level, tie));
        }
      }
    }
    if (levels[0] === level && level.recursive === undefined) {
      candidates.push(ROOT);
    }
    for (const candidate of candidates) {
      if (data.children.has(candidate)) {
        out.add(candidate);
      }
    }
  }
  return [...out];
}
