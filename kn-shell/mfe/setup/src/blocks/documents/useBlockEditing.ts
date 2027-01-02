// The selection of a block canvas and its edits (kn-dev spec p8/45 R26), shared by the PDF
// template, form and mail editors: what is added goes after the selected block of the chosen list,
// and a block that holds blocks is added into.
import { useState } from 'react';
import {
  childLists,
  getAt,
  insertAt,
  isObject,
  type Json,
  type JsonObject,
  moveAt,
  newBlock,
  type Path,
  pointerOf,
  removeAt,
  within,
} from './model.ts';
import type { Profile } from './profiles.ts';

export function useBlockEditing(
  draft: JsonObject,
  change: (next: (now: JsonObject) => JsonObject) => void,
  profile: Profile,
) {
  const [selected, setSelected] = useState<Path | null>(null);
  const [chosen, setTarget] = useState<Path>(profile.main);
  // A grid's rows and columns go with their cells: a list that is gone is no place to add to.
  const isList = profile.lists.some((list) => pointerOf(list.path) === pointerOf(chosen));
  const target = isList || Array.isArray(getAt(draft, chosen)) ? chosen : profile.main;
  const block = selected === null ? undefined : getAt(draft, selected);

  /** Adds blocks to `list` (the chosen one by default) and selects the first. */
  const insert = (
    blocks: readonly Json[],
    list: Path = target,
    /** What else the same step does to the item. */
    also: (item: JsonObject) => JsonObject = (item) => item,
  ) => {
    const now = getAt(draft, list);
    const length = Array.isArray(now) ? now.length : 0;
    // After the selected block when it is in the list, else at its end.
    const index =
      selected !== null && pointerOf(selected.slice(0, -1)) === pointerOf(list)
        ? Number(selected[selected.length - 1]) + 1
        : length;
    change((current) =>
      blocks.reduce<JsonObject>(
        (item, added, n) => insertAt(item, list, added, index + n) as JsonObject,
        also(current),
      ),
    );
    setTarget(list);
    setSelected([...list, index]);
  };
  return {
    selected,
    target,
    /** The selected block, if it is still there. */
    block: isObject(block) ? block : undefined,
    insert,
    add: (type: string) => insert([newBlock(type, profile)]),
    remove: (path: Path) => {
      change((current) => removeAt(current, path) as JsonObject);
      if (selected !== null && within(pointerOf(selected), path)) setSelected(null);
      if (within(pointerOf(target), path)) setTarget(profile.main);
    },
    move: (path: Path, delta: number) => {
      change((current) => moveAt(current, path, delta) as JsonObject);
      if (selected !== null && pointerOf(selected) === pointerOf(path)) {
        setSelected([...path.slice(0, -1), Number(path[path.length - 1]) + delta]);
      }
    },
    select: (path: Path | null) => {
      setSelected(path);
      const next = path === null ? undefined : getAt(draft, path);
      const inner = path !== null && isObject(next) ? childLists(next, path)[0] : undefined;
      // A block that holds blocks targets its first list, so the palette adds inside it.
      if (inner !== undefined) setTarget(inner.path);
    },
    choose: (list: Path) => {
      setTarget(list);
      setSelected(null);
    },
  };
}

export type BlockEditing = ReturnType<typeof useBlockEditing>;
