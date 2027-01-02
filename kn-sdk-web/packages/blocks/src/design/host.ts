// What the stage needs of a builder (kn-dev spec p11/04 R24): its tree, its selection, its catalog and
// its edits. The view builder and the report builder each implement it, so there is one overlay and one
// drag and drop.
import type { BuilderNode, ComponentNode, StageTree } from './tree.ts';

/** A slot of a component, as the stage reads it. */
export interface StageSlot {
  readonly name: string;
  readonly multiple: boolean;
  /** The keys it takes (kn-dev spec p2/44 R3); none named is any. */
  readonly accepts?: readonly string[] | null | undefined;
}

/** A component the builder may place. */
export interface StageComponent {
  readonly key: string;
  readonly displayName: string;
  readonly icon?: string | undefined;
  readonly version: string;
  readonly slots: readonly StageSlot[];
  /** The prop edited in place; absent, the first one `propsSchema` marks `x-kn-inline` (kn-dev spec p2/35 R33). */
  readonly inline?: string | undefined;
  readonly propsSchema?: Readonly<Record<string, unknown>> | undefined;
}

/** The stage's words. Each builder has its own message for each. */
export type StageText =
  | 'actions'
  | 'added'
  | 'delete'
  | 'down'
  | 'drag'
  | 'duplicate'
  | 'duplicated'
  | 'in'
  | 'inlineEdit'
  | 'moveCycle'
  | 'moved'
  | 'out'
  | 'removed'
  | 'slotFull'
  | 'slotRefuses'
  | 'stageDelete'
  | 'stageDown'
  | 'stageDrag'
  | 'stageDuplicate'
  | 'stageIn'
  | 'stageOut'
  | 'stageToolbar'
  | 'stageUp'
  | 'text'
  | 'up';

export interface StageHost {
  readonly definition: StageTree;
  readonly selected: string | null;
  readonly subscribe: (listener: () => void) => () => void;
  /** The component of `key`, when this builder may place it. */
  component(key: string): StageComponent | undefined;
  /** What a node is called by itself (its title, its text); undefined where it has nothing of its own. */
  nameOf?(node: BuilderNode): string | undefined;
  select(id: string | null): void;
  /**
   * A new node of a component, where this builder's begin with more than nothing; undefined places an
   * empty one, and `null` refuses, which the host has said why.
   */
  make?(key: string): ComponentNode | null | undefined;
  /** One undoable step; `announcement` is said aloud. */
  edit(change: <T extends StageTree>(tree: T) => T, announcement?: string): void;
  text(key: StageText, params?: Readonly<Record<string, string>>): string;
  /** Says why an edit was refused. */
  refuse(message: string): void;
  /** The words of a `$message` binding, and their edit in place. Without them such a prop is not edited here. */
  copyText?(key: string): string | undefined;
  setCopy?(key: string, text: string): void;
  /** Where a prop the stage cannot edit in place is edited. */
  focusProp?(id: string, prop: string): void;
}
