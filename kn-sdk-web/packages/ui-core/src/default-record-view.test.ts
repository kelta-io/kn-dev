// @vitest-environment node
/**
 * The core's default record page on the web (kn-dev spec ops/ui-ledger R23): the committed WASM's
 * `defaultRecordView`, through `CoreRuntime`, is the page builder's start and the page the
 * `recordPage` target opens. The page's own cases are the core's (`record_view::tests`).
 */
import { readFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { describe, expect, it, vi } from 'vitest';
import type { Host } from './host/index.ts';
import { loadUiCore } from './index.ts';
import { CoreRuntime } from './runtime.ts';
import type { AnswerResult } from './types.ts';

const here = path.dirname(fileURLToPath(import.meta.url));
const bytes = readFileSync(path.resolve(here, '../wasm/kn_ui_core_wasm_bg.wasm'));
// The shared fixture's catalog holds every key the default page places.
const fixture = JSON.parse(readFileSync(path.resolve(here, 'render-conformance/open/record-page.json'), 'utf8')) as {
  catalog: { key: string; version: string }[];
};

const host: Host = {
  http: vi.fn(() => new Promise<AnswerResult>(() => {})),
  navigate: vi.fn(),
  openExternal: vi.fn(),
  toast: vi.fn(),
  confirm: vi.fn(() => Promise.resolve(true)),
  realtimeSend: vi.fn(),
  signedOut: vi.fn(),
};

const DEALS = {
  name: 'deals',
  displayField: 'title',
  fields: [
    { name: 'createdAt', type: 'DATETIME' },
    { name: 'title', type: 'STRING' },
    { name: 'stage', type: 'PICKLIST', picklist: { stage: true, values: [] } },
  ],
};

interface Node {
  type: string;
  componentVersion: string;
  props: Record<string, unknown>;
  slots: Record<string, Node[]>;
}

async function runtime(catalog: unknown[]): Promise<CoreRuntime> {
  const core = await loadUiCore(catalog, {}, { now: '2026-03-31T12:00:00Z', renderer: 'web', slug: 'acme' }, bytes);
  return new CoreRuntime({ core, host });
}

describe('defaultRecordView', () => {
  it("builds the page at the served catalog's versions, with the fields placed or generated", async () => {
    const core = await runtime(fixture.catalog);
    const placed = core.defaultRecordView(DEALS);
    const detail = (placed.nodes as Node[])[0] as Node;
    expect(detail.type).toBe('kn.record-detail');
    expect(detail.componentVersion).toBe(fixture.catalog.find((entry) => entry.key === 'kn.record-detail')?.version);
    expect(detail.props).toEqual({ collection: 'deals', id: { $route: 'id' } });
    expect(detail.slots.header?.map((node) => node.type)).toEqual(['kn.record-header', 'kn.stage-path']);
    expect(detail.slots.body?.[0]?.slots.children?.map((node) => node.props.field)).toEqual(['title', 'stage']);
    const generated = core.defaultRecordView(DEALS, 'generated');
    expect((generated.nodes as Node[])[0]?.slots.body).toBeUndefined();
    core.dispose();
  });

  it('throws when the catalog lacks a key the page places', async () => {
    const core = await runtime(fixture.catalog.filter((entry) => entry.key !== 'kn.stage-path'));
    expect(() => core.defaultRecordView(DEALS)).toThrow('kn.stage-path is not in the catalog');
    core.dispose();
  });
});
