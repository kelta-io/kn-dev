/**
 * The render corpus's scripts (kn-dev spec p2/46 R52, R53, §7 PR 1). Each script drives the
 * stand-in core (`renderCore.ts`) and records its inputs and outputs as one `render-fixture.v1`
 * file in kn-protocol `ui/conformance/render/`. `render-fixtures.test.ts` replays every file;
 * `KN_WRITE_RENDER_FIXTURES=1` rewrites them from these scripts. A recorded output is reviewed
 * like code: it is the contract the Rust core must reproduce.
 */
import { createHash } from 'node:crypto';
import uiCatalog from '../../../ui/catalog.json' with { type: 'json' };
import blocksCatalog from '../../catalog.json' with { type: 'json' };
import compiled from '../view-runtime/compiled.json' with { type: 'json' };
import {
  type CatalogEntry,
  type CoreOutput,
  type FixtureManifest,
  type HostContext,
  type Json,
  type JsonObject,
  RenderCore,
} from './renderCore.ts';

export const CONTEXT: HostContext = {
  now: '2026-03-31T12:00:00Z',
  timeZone: 'Europe/Berlin',
  locale: 'x-fixture',
  weekStart: 1,
  renderer: 'web',
  capabilities: [],
  slug: 'acme',
};

export const LIMITS = {
  maxBytes: 262144,
  maxNodes: 500,
  maxDepth: 32,
  maxSources: 12,
  maxActions: 64,
  maxSourceConcurrency: 4,
  maxSourcePageSize: 200,
  maxBindingSegments: 16,
  sourceTimeoutMs: 5000,
  maxActionsPerEvent: 8,
};

const A11Y = new Map<string, string>(
  [
    ...(uiCatalog as unknown as { key: string; a11y?: { pattern?: string } }[]),
    ...(blocksCatalog as unknown as { key: string; a11y?: { pattern?: string } }[]),
  ].map((entry) => [entry.key, entry.a11y?.pattern ?? 'none']),
);

/** The compiled entries with each descriptor's `a11y` pattern: the fixture's `catalog`. */
export const CATALOG: readonly CatalogEntry[] = (compiled as unknown as CatalogEntry[]).map((entry) => ({
  ...entry,
  a11y: { pattern: A11Y.get(entry.key) ?? 'none' },
}));

export const KEYS: readonly string[] = CATALOG.map((entry) => entry.key);

export interface FixtureFile {
  readonly description: string;
  readonly runners?: readonly string[];
  readonly catalog: readonly CatalogEntry[];
  readonly manifest: FixtureManifest;
  readonly context: HostContext;
  readonly steps: {
    readonly note?: string;
    readonly now?: string;
    readonly input: JsonObject;
    readonly expect: { patches: JsonObject[]; effects: JsonObject[]; tree?: JsonObject };
  }[];
}

export interface Script {
  /** `<area>/<case>`: the file `render/<area>/<case>.json`. */
  readonly name: string;
  readonly description: string;
  readonly keys: readonly string[];
  readonly manifest?: FixtureManifest;
  readonly context?: Partial<HostContext>;
  run(driver: Driver): Promise<void>;
}

export interface ViewOptions {
  readonly name?: string;
  readonly area?: 'app' | 'setup';
  readonly params?: Readonly<Record<string, string>>;
  readonly preview?: boolean;
  readonly limits?: Partial<typeof LIMITS>;
}

/** A `view-renders` document for a definition, as kn-core answers it. */
export function renderDocument(definition: JsonObject, options: ViewOptions = {}): JsonObject {
  const name = options.name ?? 'acme.page';
  const hash = createHash('sha256').update(JSON.stringify(definition)).digest('hex');
  return {
    jsonapi: { version: '1.1' },
    data: {
      type: 'view-renders',
      id: name,
      attributes: { contractVersion: 1, viewVersion: 1, area: options.area ?? 'app', contentHash: hash, definition },
      meta: {
        viewStamp: {
          authzRevision: '1',
          catalogGeneration: '1',
          limitGeneration: '1',
          globalGeneration: '1',
          subjectId: '0190a0c0-0000-7000-8000-000000000001',
          tenantId: '0190a0c0-0000-7000-8000-000000000002',
        },
        effectiveLimits: { ...LIMITS, ...options.limits },
      },
    },
  };
}

export function definitionOf(parts: {
  state?: JsonObject;
  sources?: JsonObject;
  actions?: JsonObject;
  nodes: Json[];
}): JsonObject {
  return {
    schemaVersion: 1,
    state: parts.state ?? {},
    sources: parts.sources ?? {},
    actions: parts.actions ?? {},
    nodes: parts.nodes,
  };
}

export const component = (
  id: string,
  type: string,
  props: JsonObject = {},
  extra: { slots?: Record<string, Json[]>; events?: Record<string, string[]>; visible?: Json; version?: string } = {},
): JsonObject => ({
  kind: 'component',
  id,
  type,
  componentVersion: extra.version ?? (CATALOG.find((entry) => entry.key === type)?.version as string),
  props,
  slots: extra.slots ?? {},
  events: extra.events ?? {},
  ...(extra.visible === undefined ? {} : { visible: extra.visible }),
});

export const text = (id: string, value: Json, visible?: Json): JsonObject => ({
  kind: 'text',
  id,
  value,
  ...(visible === undefined ? {} : { visible }),
});

export const page = (body: Json): JsonObject => ({ jsonapi: { version: '1.1' }, ...(body as JsonObject) });

/** Drives the stand-in core and records each step. */
export class Driver {
  readonly core: RenderCore;
  readonly steps: FixtureFile['steps'] = [];
  private all: JsonObject[] = [];

  constructor(readonly file: Omit<FixtureFile, 'steps'>) {
    this.core = new RenderCore({ catalog: file.catalog, manifest: file.manifest, context: file.context });
  }

  async send(input: JsonObject, note?: string, now?: string): Promise<CoreOutput> {
    const output = await this.core.handle(input, now);
    this.steps.push({
      ...(note === undefined ? {} : { note }),
      ...(now === undefined ? {} : { now }),
      input,
      expect: { patches: output.patches, effects: output.effects },
    });
    this.all.push(...output.effects);
    return output;
  }

  /** The latest effect of `kind` (and matching `test`), or a thrown error. */
  last(kind: string, test: (effect: JsonObject) => boolean = () => true): JsonObject {
    const found = [...this.all].reverse().find((effect) => effect.kind === kind && test(effect));
    if (found === undefined) throw new Error(`no ${kind} effect`);
    return found;
  }

  http(path: string | RegExp): JsonObject {
    return this.last('http', (effect) =>
      typeof path === 'string' ? effect.path === path : path.test(String(effect.path)),
    );
  }

  /** The guard timer the core armed with an http effect: the effect right after it. */
  guard(http: JsonObject): JsonObject {
    const index = this.all.indexOf(http);
    const next = this.all[index + 1];
    if (next?.kind !== 'timer') throw new Error('no guard timer');
    return next;
  }

  open(options: ViewOptions = {}): Promise<CoreOutput> {
    return this.send(
      {
        kind: 'open',
        target: {
          view: options.name ?? 'acme.page',
          ...(options.params === undefined ? {} : { params: options.params }),
        },
        sizeClass: 'regular',
        ...(options.area === undefined ? {} : { area: options.area }),
        ...(options.preview === undefined ? {} : { preview: options.preview }),
      },
      'open: a watch first',
    );
  }

  /** The server acknowledges the newest `view.subscribe`. */
  ack(): Promise<CoreOutput> {
    const subscribe = this.last('realtime.send', (effect) => (effect.frame as JsonObject).type === 'view.subscribe');
    return this.send(
      {
        kind: 'realtime',
        frame: {
          type: 'view.subscribed',
          subscriptionId: (subscribe.frame as JsonObject).subscriptionId as string,
          watchGeneration: '0190a0c0-0000-7000-8000-0000000000aa',
          sequence: '1',
        },
      },
      'the ack: the render read goes after it',
    );
  }

  answer(effect: JsonObject, result: JsonObject, note?: string): Promise<CoreOutput> {
    return this.send({ kind: 'answer', id: effect.id as string, result }, note);
  }

  ok(
    effect: JsonObject,
    body: Json,
    note?: string,
    headers: JsonObject = { 'Content-Type': 'application/vnd.api+json' },
  ): Promise<CoreOutput> {
    return this.answer(effect, { status: 200, headers, body }, note);
  }

  status(effect: JsonObject, status: number, note?: string): Promise<CoreOutput> {
    return this.answer(
      effect,
      {
        status,
        headers: { 'Content-Type': 'application/vnd.api+json' },
        body: {
          jsonapi: { version: '1.1' },
          errors: [
            { status: String(status), code: status === 404 ? 'NOT_FOUND' : status === 403 ? 'FORBIDDEN' : 'INTERNAL' },
          ],
        },
      },
      note,
    );
  }

  fire(timer: JsonObject, note?: string): Promise<CoreOutput> {
    return this.answer(timer, { fired: true }, note);
  }

  event(node: string, name: string, payload?: Json, note?: string, generation?: string): Promise<CoreOutput> {
    return this.send(
      {
        kind: 'event',
        session: 's1',
        generation: generation ?? (this.core.tree('s1')?.generation as string),
        node,
        name,
        ...(payload === undefined ? {} : { payload }),
      },
      note,
    );
  }

  /** Open, ack and answer the render: the view is admitted. */
  async view(definition: JsonObject, options: ViewOptions = {}): Promise<CoreOutput> {
    await this.open(options);
    if (options.area !== 'setup') await this.ack();
    return this.ok(this.http(/\/render$/), renderDocument(definition, options), 'the render answer');
  }

  finish(): FixtureFile {
    const last = this.steps.at(-1);
    const tree = this.core.tree('s1');
    if (last !== undefined && tree !== undefined) last.expect.tree = tree;
    return { ...this.file, steps: this.steps };
  }
}

export async function record(script: Script): Promise<FixtureFile> {
  const keys = new Set(script.keys);
  const driver = new Driver({
    description: script.description,
    catalog: CATALOG.filter((entry) => keys.has(entry.key)),
    manifest: script.manifest ?? {},
    context: { ...CONTEXT, ...script.context },
  });
  try {
    await script.run(driver);
  } catch (error) {
    throw new Error(
      `${script.name}: ${String(error)}\n${JSON.stringify(
        driver.steps.map((step) => step.expect.effects),
        null,
        1,
      )}`,
    );
  }
  return driver.finish();
}

/** Replays a recorded file: the outputs of every step, and the tree the patches build. */
export async function replay(file: FixtureFile): Promise<{ outputs: CoreOutput[]; trees: (JsonObject | undefined)[] }> {
  const core = new RenderCore({ catalog: file.catalog, manifest: file.manifest, context: file.context });
  const outputs: CoreOutput[] = [];
  const trees: (JsonObject | undefined)[] = [];
  for (const step of file.steps) {
    outputs.push(await core.handle(step.input, step.now));
    trees.push(core.tree('s1'));
  }
  return { outputs, trees };
}
