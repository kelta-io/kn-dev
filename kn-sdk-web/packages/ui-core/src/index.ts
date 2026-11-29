/**
 * `@kn/ui-core` (kn-dev spec p2/46 R6): the shared UI core for the web. `loadUiCore` compiles the
 * committed WASM on demand (importing the package fetches nothing); `createDriver` runs it.
 */
import type { CoreHandle } from './driver.ts';

export { type CoreHandle, createDriver, type Driver, type DriverOptions } from './driver.ts';
export { execute, externalAllowed, type Host, pathAllowed } from './host/index.ts';
export type { AnswerResult, CoreEffect, CoreInput, CoreOutput, HttpEffect, RenderPatch } from './types.ts';

/** One workspace's core over the catalog (an array of entries), the UI manifest and R10's context. */
export async function loadUiCore(
  catalog: unknown,
  manifest: unknown,
  context: unknown,
  bytes?: Uint8Array,
): Promise<CoreHandle & { tree(session: string): string | undefined }> {
  const module = await import('../wasm/kn_ui_core_wasm.js');
  await module.default(bytes === undefined ? {} : { module_or_path: bytes.slice() });
  return new module.UiCore(JSON.stringify(catalog), JSON.stringify(manifest), JSON.stringify(context));
}
