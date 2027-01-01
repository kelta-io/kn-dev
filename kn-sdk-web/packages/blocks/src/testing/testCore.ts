/** The story core over the committed WASM, for tests and benches: they have no server to fetch it from. */
import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import type { CoreRuntime } from '@kn/ui-core';
import { loadReportCore } from './reportCore.tsx';
import { loadStoryCore } from './StoryCore.tsx';

const wasm = (): Uint8Array => readFileSync(join(import.meta.dirname, '../../../ui-core/wasm/kn_ui_core_wasm_bg.wasm'));

export const loadTestCore = (): Promise<CoreRuntime> => loadStoryCore(wasm());

/** The report builder's: one that opens pages and answers their figures. */
export const loadTestReportCore = (): Promise<CoreRuntime> => loadReportCore(wasm());
