/**
 * `@kn/ui-core` (kn-dev spec p2/46 R6): the shared UI core for the web. `loadUiCore` compiles the
 * committed WASM on demand (importing the package fetches nothing); `createDriver` runs it.
 */
import type { CoreHandle } from './driver.ts';
import type { CoreLocale } from './locale.ts';

export type { ChartGeometry, ChartOffer, ChartShape, ChartSuggestion } from './chart.ts';
export { type CoreHandle, createDriver, type Driver, type DriverOptions } from './driver.ts';
export {
  execute,
  externalAllowed,
  type FilesSaveEffect,
  FileTable,
  geolocationLocate,
  type Host,
  type Located,
  type LocateRequest,
  pathAllowed,
  type RouteHistory,
  type ScanRequest,
  type ScanResult,
  saveAllowed,
  scannerAvailable,
  sendUpload,
  uploadAllowed,
  webScan,
} from './host/index.ts';
export { drawInk, type InkContext, type InkRequest, inkAllowed, inkPixels, renderInk } from './host/ink.ts';
export { type CoreLocale, type FormatSpec, formatSpec, intlLocale, pluralOf } from './locale.ts';
export {
  type CoreExports,
  CoreRuntime,
  type CoreRuntimeOptions,
  type OpenOptions,
  type OpenTarget,
  type TemplateOmission,
  type ViewTemplateFill,
} from './runtime.ts';
export { type NodeRecord, TreeStore } from './store.ts';
export type {
  AnswerResult,
  CoreEffect,
  CoreInput,
  CoreOutput,
  HttpEffect,
  RenderPatch,
  RenderTree,
  RenderTreeNode,
} from './types.ts';

/**
 * One workspace's core over the catalog (an array of entries), the UI manifest and R10's context.
 * `locale` draws every display text (R11: `intlLocale(tag)` on the web); without one the core uses
 * the fixture locale `x-fixture` (R52), for tests.
 */
export async function loadUiCore(
  catalog: unknown,
  manifest: unknown,
  context: unknown,
  bytes?: Uint8Array,
  locale?: CoreLocale,
): Promise<
  CoreHandle & {
    tree(session: string): string | undefined;
    theme(): string;
    matchRoute(path: string): string;
    importHtml(html: string): string;
    /** The default record page of a definition's attributes (JSON), as JSON (ops/ui-ledger R23). */
    defaultRecordView(definition: string, body: 'fields' | 'generated'): string;
    /** A view template filled against a definition's attributes, as JSON (kn-dev spec p8/33 R7). */
    fillViewTemplate(template: string, kind: 'view' | 'detail.page', definition: string): string;
    /** The pixels of a `kn.chart` model at a size, as JSON (kn-dev spec p11/04 R31). */
    chartGeometry(model: string, width: number, height: number): string;
    /** The charts that fit a data set, best first, as JSON (kn-dev spec p11/04 R23). */
    chartSuggest(shape: string): string;
  }
> {
  const module = await import('../wasm/kn_ui_core_wasm.js');
  await module.default(bytes === undefined ? {} : { module_or_path: bytes.slice() });
  const core = new module.UiCore(JSON.stringify(catalog), JSON.stringify(manifest), JSON.stringify(context), locale);
  return Object.assign(core, { chartGeometry: module.chartGeometry, chartSuggest: module.chartSuggest });
}
