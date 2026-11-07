// The view builder's state (spec p2/35), outside React so a canvas of 500 nodes (R23) repaints only
// what a selection changes: each node subscribes to its own slice. The server is the only
// validator (R9): every edit asks it, and only the newest answer counts.
import type { ViewUpgradePreview } from '@kn/blocks/view-runtime';
import { type ApiClient, classifyError, type ViewDefinition } from '@kn/sdk';
import { commit, type EditHistory, redo, startHistory, undo } from './model.ts';

/** A catalog entry, as `GET /api/components` serves it (spec p2/35 C2). */
export interface Descriptor {
  readonly key: string;
  readonly displayName: string;
  readonly category: string;
  readonly version: string;
  readonly placements: readonly string[];
  readonly bundle?: 'setup' | null;
  readonly propsSchema: Readonly<Record<string, unknown>>;
  readonly slots: readonly { readonly name: string; readonly multiple: boolean; readonly description: string }[];
  readonly events: readonly { readonly name: string; readonly description: string }[];
}

export interface Diagnostic {
  readonly severity: 'error' | 'warning';
  readonly code: string;
  readonly pointer: string;
  readonly message: string;
}

/** The attributes of the page drawer (R8). */
export interface PageFields {
  readonly displayName: string;
  readonly description: string | null;
  readonly requiredPermission: string | null;
}

export interface ViewRow extends PageFields {
  readonly id: string;
  readonly name: string;
  readonly area: 'app' | 'setup';
  readonly published: boolean;
  readonly definition: ViewDefinition;
  readonly etag: string | null;
}

export type Check = 'checking' | 'checked' | 'failed';
export type Panel = 'page' | 'history' | null;

export interface BuilderState {
  readonly phase: 'loading' | 'ready' | 'missing' | 'failed';
  readonly row: ViewRow | null;
  readonly page: PageFields;
  readonly history: EditHistory;
  readonly catalog: readonly Descriptor[];
  readonly selected: string | null;
  readonly diagnostics: readonly Diagnostic[];
  readonly check: Check;
  readonly saving: boolean;
  readonly conflict: boolean;
  /** Set after a publish, until the next edit (R19). */
  readonly published: boolean;
  readonly previewing: boolean;
  readonly panel: Panel;
  /** The upgrade under review (R18): nothing changes until the author applies it. */
  readonly upgrade: ViewUpgradePreview | null;
  readonly announcement: string;
  /** The message key of the last refused write, for a toast. */
  readonly refusal: string | null;
}

export const VALIDATION_DEBOUNCE_MS = 400;

const NO_PAGE: PageFields = { displayName: '', description: null, requiredPermission: null };

interface Resource {
  readonly id: string;
  readonly attributes: Readonly<Record<string, unknown>>;
}

interface Timers {
  setTimeout(run: () => void, ms: number): unknown;
  clearTimeout(handle: unknown): void;
  now(): number;
}

const BROWSER_TIMERS: Timers = {
  setTimeout: (run, ms) => globalThis.setTimeout(run, ms),
  clearTimeout: (handle) => globalThis.clearTimeout(handle as ReturnType<typeof setTimeout>),
  now: () => Date.now(),
};

function rowOf(resource: Resource, etag: string | null): ViewRow {
  const { attributes: a } = resource;
  return {
    id: resource.id,
    name: String(a.name),
    area: a.area === 'app' ? 'app' : 'setup',
    published: a.published === true,
    displayName: String(a.displayName ?? ''),
    description: typeof a.description === 'string' ? a.description : null,
    requiredPermission: typeof a.requiredPermission === 'string' ? a.requiredPermission : null,
    definition: a.definition as ViewDefinition,
    etag,
  };
}

const samePage = (a: PageFields, b: PageFields): boolean =>
  a.displayName === b.displayName && a.description === b.description && a.requiredPermission === b.requiredPermission;

export class BuilderStore {
  private value: BuilderState = {
    phase: 'loading',
    row: null,
    page: NO_PAGE,
    history: startHistory({ schemaVersion: 1, state: {}, sources: {}, actions: {}, nodes: [] }),
    catalog: [],
    selected: null,
    diagnostics: [],
    check: 'checking',
    saving: false,
    conflict: false,
    published: false,
    previewing: false,
    panel: null,
    upgrade: null,
    announcement: '',
    refusal: null,
  };
  private readonly listeners = new Set<() => void>();
  private timer: unknown;
  /** The newest validation asked for: an older answer is dropped (R9). */
  private asked = 0;

  constructor(
    private readonly api: ApiClient,
    private readonly viewName: string,
    private readonly timers: Timers = BROWSER_TIMERS,
  ) {}

  readonly subscribe = (listener: () => void): (() => void) => {
    this.listeners.add(listener);
    return () => this.listeners.delete(listener);
  };

  readonly get = (): BuilderState => this.value;

  private set(change: Partial<BuilderState>): void {
    this.value = { ...this.value, ...change };
    for (const listener of this.listeners) {
      listener();
    }
  }

  get definition(): ViewDefinition {
    return this.value.history.present;
  }

  /** Whether the draft differs from what is stored. */
  dirty(state: BuilderState = this.value): boolean {
    const { row } = state;
    return (
      row !== null &&
      (!samePage(state.page, row) ||
        (state.history.present !== row.definition &&
          JSON.stringify(state.history.present) !== JSON.stringify(row.definition)))
    );
  }

  /** Whether publish is open: the newest answer is in, with no error (R10). */
  publishable(state: BuilderState = this.value): boolean {
    return state.check === 'checked' && !state.diagnostics.some((item) => item.severity === 'error');
  }

  async load(): Promise<void> {
    try {
      const [row, catalog] = await Promise.all([this.readRow(), this.readCatalog()]);
      if (row === null) {
        this.set({ phase: 'missing' });
        return;
      }
      this.set({ phase: 'ready', catalog });
      this.open(row);
    } catch {
      this.set({ phase: 'failed' });
    }
  }

  private open(row: ViewRow): void {
    this.set({
      row,
      page: { displayName: row.displayName, description: row.description, requiredPermission: row.requiredPermission },
      history: startHistory(row.definition),
      selected: null,
      conflict: false,
    });
    this.validate();
  }

  private async readRow(): Promise<ViewRow | null> {
    const list = await this.api.get<{ readonly data: readonly Resource[] }>('/api/ui-views', {
      query: { 'filter[name][eq]': this.viewName },
    });
    const [found] = list.data.data;
    if (found === undefined) {
      return null;
    }
    const one = await this.api.get<{ readonly data: Resource }>(`/api/ui-views/${found.id}`);
    return rowOf(one.data.data, one.etag);
  }

  private async readCatalog(): Promise<readonly Descriptor[]> {
    const entries: Descriptor[] = [];
    type Page = {
      readonly data: readonly Resource[];
      readonly links?: { readonly next?: string | null };
    };
    let reply = await this.api.get<Page>('/api/components', { query: { 'page[size]': '200' } });
    for (;;) {
      entries.push(...reply.data.data.map((item) => item.attributes as unknown as Descriptor));
      const next = reply.data.links?.next;
      if (typeof next !== 'string') {
        return entries;
      }
      reply = await this.api.getLink<Page>(next);
    }
  }

  /** One committed edit of the definition: undoable, and checked by the server. */
  edit(change: (definition: ViewDefinition) => ViewDefinition, announcement = ''): void {
    const next = change(this.definition);
    if (next === this.definition) {
      return;
    }
    this.set({
      history: commit(this.value.history, next, this.timers.now()),
      published: false,
      announcement,
    });
    this.validate();
  }

  setPage(page: PageFields): void {
    this.set({ page, published: false });
  }

  undo(): void {
    this.replay(undo(this.value.history));
  }

  redo(): void {
    this.replay(redo(this.value.history));
  }

  private replay(history: EditHistory): void {
    if (history !== this.value.history) {
      this.set({ history, published: false });
      this.validate();
    }
  }

  select(selected: string | null): void {
    if (selected !== this.value.selected) {
      this.set({ selected });
    }
  }

  setPanel(panel: Panel): void {
    this.set({ panel });
  }

  reviewUpgrade(upgrade: ViewUpgradePreview | null): void {
    this.set({ upgrade });
  }

  setPreviewing(previewing: boolean): void {
    this.set({ previewing });
  }

  clearRefusal(): void {
    this.set({ refusal: null });
  }

  /** Schedules a check of the current draft. A failed request is "not checked", never valid. */
  private validate(): void {
    this.asked += 1;
    const ticket = this.asked;
    this.set({ check: 'checking' });
    this.timers.clearTimeout(this.timer);
    this.timer = this.timers.setTimeout(() => void this.ask(ticket), VALIDATION_DEBOUNCE_MS);
  }

  private async ask(ticket: number): Promise<void> {
    try {
      const reply = await this.api.post<{
        readonly data: { readonly attributes: { readonly diagnostics: readonly Diagnostic[] } };
      }>('/api/ui-view-validations', {
        data: {
          type: 'view-validations',
          attributes: { definition: this.definition, published: true, area: this.value.row?.area ?? 'app' },
        },
      });
      if (ticket === this.asked) {
        this.set({ check: 'checked', diagnostics: reply.data.data.attributes.diagnostics });
      }
    } catch {
      if (ticket === this.asked) {
        this.set({ check: 'failed' });
      }
    }
  }

  /** One `PATCH` under `If-Match` (R12); `published` rides in the same write (R14). */
  async save(published?: boolean): Promise<void> {
    const { row, page, saving } = this.value;
    if (row === null || saving) {
      return;
    }
    const definition = this.definition;
    this.set({ saving: true, refusal: null });
    try {
      const reply = await this.api.patch<{ readonly data: Resource }>(
        `/api/ui-views/${row.id}`,
        {
          data: {
            type: 'ui-views',
            id: row.id,
            attributes: { ...page, definition, ...(published === undefined ? {} : { published }) },
          },
        },
        row.etag === null ? {} : { ifMatch: row.etag },
      );
      this.set({
        saving: false,
        row: { ...rowOf(reply.data.data, reply.etag), definition },
        published: published === true,
      });
    } catch (error) {
      const stale = classifyError(error) === 'stale-write';
      this.set({ saving: false, conflict: stale, refusal: stale ? null : 'core.builder.saveRefused' });
    }
  }

  /** Drops the draft for the stored view (R12, R17). */
  async reload(): Promise<void> {
    const row = await this.readRow();
    if (row !== null) {
      this.open(row);
    }
  }

  keepDraft(): void {
    this.set({ conflict: false, panel: 'history' });
  }

  dispose(): void {
    this.timers.clearTimeout(this.timer);
    this.asked += 1;
  }
}
