// `@kn/blocks/design` (kn-dev spec p11/04 R24): the stage a builder edits a page on. It is its own entry on
// the shared list, and no end-user page imports it.
export { usePathField } from '../field-binder/useFields.ts';
export { FormatControls, type FormatControlsProps } from '../field-display/FormatControls.tsx';
export { drawnBox } from '../web/stageBox.ts';
export {
  ConflictDialog,
  type ConflictDialogProps,
  EditSessionParts,
  type EditSessionPartsProps,
  type Undoable,
  UndoRedo,
  useEditSession,
} from './EditSession.tsx';
export {
  COMPONENT_DRAG,
  clickPlace,
  dragging,
  dragRefused,
  dropComponent,
  dropNode,
  endDrag,
  intoPlace,
  NODE_DRAG,
  placeComponent,
  slotAccepts,
  slotHasRoom,
  startDrag,
} from './edits.ts';
export { COALESCE_MS, commit, type EditHistory, redo, startHistory, UNDO_DEPTH, undo } from './history.ts';
export type { StageComponent, StageHost, StageSlot, StageText } from './host.ts';
export { Outline, type OutlineExtras, type OutlineProps, type OutlineTestIds } from './Outline.tsx';
export {
  type DrawnPages,
  PageImage,
  PagePreview,
  type PagePreviewProps,
  usePagePictures,
} from './PagePreview.tsx';
export { PAGES_AFTER_MS, type PagePicture, PagePictures, type Pictures, type PicturesState } from './pages.ts';
export { StageSurface, type StageSurfaceProps } from './StageSurface.tsx';
export {
  canonical,
  changedMembers,
  draftKey,
  EditSession,
  isStaleWrite,
  type KeptDraft,
  type Loaded,
  type Outcome,
  readDraft,
  type Saved,
  type Saving,
  type SessionDeps,
  type SessionPort,
  type SessionState,
  StaleWrite,
  same,
} from './session.ts';
export { type Box, type DropTarget, dropTarget, EDGE, type Point, type StageBox } from './stageDrop.ts';
export {
  type BuilderNode,
  type ComponentNode,
  duplicateNode,
  insertNode,
  isWithin,
  type Located,
  locate,
  moveNode,
  newComponent,
  newNodeId,
  outPlace,
  type Place,
  removeNode,
  type StageTree,
  siblingPlace,
  updateNode,
  walk,
} from './tree.ts';
