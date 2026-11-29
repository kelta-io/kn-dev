/**
 * The documents that cross the core's boundary (kn-dev spec p2/46 R20), generated from
 * kn-protocol's schemas into `@kn/protocol` (`scripts/generate-protocol-types.mjs`):
 * `ui/core-input.v1`, `ui/core-effect.v1`, `ui/render-patch.v1`, `ui/render-tree.v1` and each
 * key's `render-models/<key>.v1` (`RenderModel<Key>`). They cross as JSON text.
 */
import type { CoreEffect, CoreEffectHttp, CoreInputAnswer, RenderPatch } from '@kn/protocol';

export type {
  CoreEffect,
  CoreInput,
  RenderPatch,
  RenderTree,
  RenderTreeNode,
} from '@kn/protocol';

/** An `http` effect: a workspace-relative path the host sends with its own origin and credentials. */
export type HttpEffect = CoreEffectHttp;

/** What one `handle` answers. */
export interface CoreOutput {
  readonly patches: readonly RenderPatch[];
  readonly effects: readonly CoreEffect[];
}

/** An answer's `result` (`core-input.v1` `$defs/answer`). */
export type AnswerResult = CoreInputAnswer['result'];
