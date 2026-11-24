// The view builder's state (spec p2/35), outside React so a canvas of 500 nodes (R23) repaints only
// what a selection changes: each node subscribes to its own slice. The server is the only
// validator (R9): every edit asks it, and only the newest answer counts.
import type { ViewUpgradePreview } from '@kn/blocks/view-runtime';
import {
  type ApiClient,
  type CollectionSchema,
  classifyError,
  fetchCollectionDefinition,
  isApiError,
  records,
  type ViewDefinition,
} from '@kn/sdk';
import { commit, type EditHistory, redo, startHistory, undo } from './model.ts';
import { assignRecordPage, defaultAssignment, type PageKind, recordPageOf } from './recordPage.ts';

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

/** A message's text: a string, or a plural map with `other` (spec p2/41 → Copy). */
export type MessageText = string | (Readonly<Record<string, string>> & { readonly other: string });

/** `GET /api/ui/messages`: the author's catalog, in the locale core chose. */
export interface MessageCatalog {
  readonly locale: string;
  readonly messages: Readonly<Record<string, MessageText>>;
}

/** The text an author edits: a plural map's `other` form. */
export const plainText = (text: MessageText | undefined): string | undefined =>
  text === undefined ? undefined : typeof text === 'string' ? text : text.other;

/** The text a `$message` key shows now: the author's unsaved edit, else the catalog's. */
export const copyText = (
  state: { readonly messages: MessageCatalog | null; readonly copy: Readonly<Record<string, string>> },
  key: string,
): string | undefined => state.copy[key] ?? plainText(state.messages?.messages[key]);

export type Check = 'checking' | 'checked' | 'failed';
/**
 * A record page's assignment after a publish (R16): `offered` until the author assigns it,
 * `failed` when the assignment was refused (the view stays published and unassigned).
 */
export type Assigning = 'none' | 'offered' | 'assigning' | 'assigned' | 'failed';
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
  /** The live design stage draws nothing (a route sample or a record missing): the outline opens. */
  readonly stageBlank: boolean;
  readonly panel: Panel;
  /** The upgrade under review (R18): nothing changes until the author applies it. */
  readonly upgrade: ViewUpgradePreview | null;
  readonly announcement: string;
  /** The message key of the last refused write, for a toast. */
  readonly refusal: string | null;
  /** The author's message catalog; null when it could not be read, and copy is then not editable. */
  readonly messages: MessageCatalog | null;
  /** Copy edited in place, by message key, written on the next save. */
  readonly copy: Readonly<Record<string, string>>;
  /** A refused copy write, by message key: the server's detail, or null for the generic text. */
  readonly copyErrors: Readonly<Record<string, string | null>>;
  /** The collection the view is the record page or record form of (R16), or null. */
  readonly recordCollection: string | null;
  /** Which of the two it is, with its blocks and slot; null with no collection. */
  readonly recordKind: PageKind | null;
  /** That collection's schema, for its fields; null until read, or when it cannot be. */
  readonly schema: CollectionSchema | null;
  readonly assigning: Assigning;
  /**
   * The keys of the tenant's isolated module blocks (kn-dev spec p4/14 C17: the manifest's
   * `ui-isolated-modules`), whose props the inspector marks: what a view binds into one can reach
   * the module's server. Empty when the manifest could not be read.
   */
  readonly isolatedKeys: readonly string[];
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

/** A refusal's text for the copy field: the error pointing at `text`, else the first one. */
function refusalDetail(error: unknown): string | null {
  if (!isApiError(error)) {
    return null;
  }
  const item = error.errors.find((entry) => entry.source?.pointer === '/data/attributes/text') ?? error.errors[0];
  return item?.detail ?? item?.title ?? null;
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
    stageBlank: false,
    panel: null,
    upgrade: null,
    announcement: '',
    refusal: null,
    messages: null,
    copy: {},
    copyErrors: {},
    recordCollection: null,
    recordKind: null,
    schema: null,
    assigning: 'none',
    isolatedKeys: [],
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
      (Object.keys(state.copy).length > 0 ||
        !samePage(state.page, row) ||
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
      // The message catalog is not needed to edit structure: without it, a `$message` prop shows
      // its key and its copy is not editable.
      const [row, catalog, messages, isolatedKeys] = await Promise.all([
        this.readRow(),
        this.readCatalog(),
        this.readMessages().catch(() => null),
        this.readIsolatedKeys().catch((): readonly string[] => []),
      ]);
      if (row === null) {
        this.set({ phase: 'missing' });
        return;
      }
      this.set({ phase: 'ready', catalog, messages, isolatedKeys });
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
      copy: {},
      copyErrors: {},
    });
    this.followRecordPage();
    this.validate();
  }

  /**
   * Keeps `recordCollection` and its schema in step with the draft: the fields of the collection
   * the draft's record page names (R16). A schema that cannot be read leaves the palette without
   * fields; the canvas then shows field names.
   */
  private followRecordPage(): void {
    const page = recordPageOf(this.definition);
    const collection = page?.collection ?? null;
    const recordKind = page?.kind ?? null;
    if (recordKind !== this.value.recordKind) {
      this.set({ recordKind });
    }
    if (collection === this.value.recordCollection) {
      return;
    }
    this.set({ recordCollection: collection, schema: null });
    if (collection === null) {
      return;
    }
    fetchCollectionDefinition(this.api, collection).then(
      (schema) => {
        if (this.value.recordCollection === collection) {
          this.set({ schema });
        }
      },
      () => undefined,
    );
  }

  private async readMessages(): Promise<MessageCatalog> {
    const reply = await this.api.get<{
      readonly data: { readonly id: string; readonly attributes: { readonly messages?: unknown } };
    }>('/api/ui/messages');
    const { id, attributes } = reply.data.data;
    const messages = attributes.messages;
    return {
      locale: id,
      messages: typeof messages === 'object' && messages !== null ? (messages as MessageCatalog['messages']) : {},
    };
  }

  /** The `exposes` keys of the manifest's included `ui-isolated-modules` (kn-dev spec p4/14 C9). */
  private async readIsolatedKeys(): Promise<readonly string[]> {
    const reply = await this.api.get<{ readonly included?: unknown }>('/api/ui/manifest');
    const included = reply.data.included;
    const keys = new Set<string>();
    for (const item of Array.isArray(included) ? included : []) {
      const resource = item as { readonly type?: unknown; readonly attributes?: { readonly exposes?: unknown } };
      const exposes = resource.attributes?.exposes;
      if (resource.type === 'ui-isolated-modules' && typeof exposes === 'object' && exposes !== null) {
        for (const key of Object.keys(exposes)) {
          keys.add(key);
        }
      }
    }
    return [...keys].sort();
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
    this.followRecordPage();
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
      this.followRecordPage();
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

  setStageBlank(stageBlank: boolean): void {
    if (this.value.stageBlank !== stageBlank) {
      this.set({ stageBlank });
    }
  }

  copyText(key: string, state: BuilderState = this.value): string | undefined {
    return copyText(state, key);
  }

  /** Edits a message's text in place; the binding is untouched, and the next save writes it. */
  setCopy(key: string, text: string): void {
    const { [key]: _old, ...errors } = this.value.copyErrors;
    this.set({ copy: { ...this.value.copy, [key]: text }, copyErrors: errors, published: false });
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
    // Copy first, then the view. A view never goes live naming copy that is not written yet, and a
    // refused copy write stops the save before the view's PATCH, so the author fixes one field and
    // saves again. A copy write that succeeded stays written: each message is its own row.
    if (!(await this.saveCopy(row.area))) {
      this.set({ saving: false });
      return;
    }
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
        ...(published === false ? { assigning: 'none' as const } : {}),
      });
      if (published === true) {
        await this.offerAssignment();
      }
    } catch (error) {
      const stale = classifyError(error) === 'stale-write';
      this.set({ saving: false, conflict: stale, refusal: stale ? null : 'core.builder.saveRefused' });
    }
  }

  /**
   * Writes each edited message as the `ui-messages` row of the author's locale: a `PATCH` of the
   * row when the key has one in that locale, else a new locale variant in the view's area.
   * Answers whether every write succeeded.
   */
  private async saveCopy(area: ViewRow['area']): Promise<boolean> {
    const { messages, copy } = this.value;
    const edits = Object.entries(copy);
    if (edits.length === 0) {
      return true;
    }
    if (messages === null) {
      return false;
    }
    const rows = records(this.api, 'ui-messages');
    let ok = true;
    for (const [key, text] of edits) {
      try {
        const found = await rows.list({ filter: { key: { eq: key }, locale: { eq: messages.locale } } });
        const [existing] = found.data;
        const base = (existing?.attributes.text as MessageText | undefined) ?? messages.messages[key];
        const value = typeof base === 'object' && base !== null ? { ...base, other: text } : text;
        if (existing === undefined) {
          await rows.create({ attributes: { key, locale: messages.locale, area, text: value } });
        } else {
          await rows.update(existing.id, { attributes: { text: value } });
        }
        const { [key]: _written, ...rest } = this.value.copy;
        this.set({
          copy: rest,
          messages: { ...messages, messages: { ...this.value.messages?.messages, [key]: value } },
        });
      } catch (error) {
        ok = false;
        this.set({ copyErrors: { ...this.value.copyErrors, [key]: refusalDetail(error) } });
      }
    }
    return ok;
  }

  /**
   * After a record page's publish (R16): offers to assign it, unless the collection's page for
   * every profile is this view already. A failed read offers it anyway; assigning answers.
   */
  private async offerAssignment(): Promise<void> {
    const { row, recordCollection, recordKind } = this.value;
    if (row === null || recordCollection === null || recordKind === null) {
      return;
    }
    try {
      const existing = await defaultAssignment(this.api, recordCollection, recordKind.slot);
      const assigned =
        existing?.active === true && existing.target?.kind === 'view' && existing.target.ref === row.name;
      this.set({ assigning: assigned ? 'none' : 'offered' });
    } catch {
      this.set({ assigning: 'offered' });
    }
  }

  /**
   * Assigns the published record page to its collection for every profile. The view's write came
   * first, so a refusal here leaves a published, unassigned view, and says so (R16).
   */
  async assign(): Promise<boolean> {
    const { row, recordCollection, recordKind, assigning } = this.value;
    if (row === null || recordCollection === null || recordKind === null || assigning === 'assigning') {
      return false;
    }
    this.set({ assigning: 'assigning' });
    try {
      await assignRecordPage(this.api, recordCollection, row.name, row.area, recordKind.slot);
      this.set({ assigning: 'assigned' });
      return true;
    } catch {
      this.set({ assigning: 'failed' });
      return false;
    }
  }

  /**
   * "Start from the detail page" on a record form (spec p2/34 Q1): replaces the draft with the form
   * derived from the collection's detail page, as one undoable edit. Answers whether it did.
   */
  async startFromDetail(
    derive: (schema: CollectionSchema) => Promise<ViewDefinition>,
    announcement: string,
  ): Promise<boolean> {
    const { schema, recordKind } = this.value;
    if (schema === null || recordKind?.slot !== 'form.page') {
      return false;
    }
    try {
      const next = await derive(schema);
      this.edit(() => next, announcement);
      return true;
    } catch {
      return false;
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
