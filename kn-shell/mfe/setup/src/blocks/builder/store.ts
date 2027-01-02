// The view builder's state (spec p2/35), outside React so a canvas of 500 nodes (R23) repaints only
// what a selection changes: each node subscribes to its own slice. The server is the only
// validator (R9): every edit asks it, and only the newest answer counts. What is edited, its undo
// steps, its draft and its conflicts are an `EditSession`'s (spec p8/45).
import type { BlocksEditing, FieldSample } from '@kn/blocks';
import { changedMembers, draftKey, EditSession, type Outcome, type SessionPort, StaleWrite } from '@kn/blocks/design';
import type { ViewUpgradePreview } from '@kn/blocks/view-runtime';
import {
  type ApiClient,
  type CollectionSchema,
  fetchCollectionDefinition,
  isApiError,
  records,
  type ViewDefinition,
} from '@kn/sdk';
import { locate } from './model.ts';
import {
  type Assignment,
  type Audience,
  assignmentFor,
  assignmentsOf,
  assignRecordPage,
  type PageKind,
  profileNames,
  type RecordPage,
  recordPageOf,
  viewDisplayNames,
  viewOf,
} from './recordPage.ts';

/** A catalog entry, as `GET /api/components` serves it (spec p2/35 C2). */
export interface Descriptor {
  readonly key: string;
  readonly displayName: string;
  readonly category: string;
  readonly icon?: string;
  readonly version: string;
  readonly placements: readonly string[];
  readonly bundle?: 'setup' | null;
  readonly propsSchema: Readonly<Record<string, unknown>>;
  readonly slots: readonly {
    readonly name: string;
    readonly multiple: boolean;
    readonly description: string;
    /** The keys the slot takes (kn-dev spec p2/44 R3); absent takes any key. */
    readonly accepts?: readonly string[];
    readonly 'x-kn-design'?: 'expand-all';
  }[];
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
  /** Agents may show this view by name (kn-dev spec p8/10 R1). */
  readonly offeredToAgents: boolean;
}

export interface ViewRow extends PageFields {
  readonly id: string;
  readonly name: string;
  readonly area: 'app' | 'setup';
  readonly published: boolean;
  readonly definition: ViewDefinition;
  readonly etag: string | null;
}

/** What the builder edits of a view (spec p8/45 R8a): its page fields, its definition and its words. */
export interface ViewDraft extends PageFields {
  readonly definition: ViewDefinition;
  /** The words edited in place, by message key: rows of their own, written before the view. */
  readonly copy: Readonly<Record<string, string>>;
  /** The view as the server has it, which no edit changes. */
  readonly stored: ViewRow;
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
  state: { readonly messages: MessageCatalog | null; readonly view: Pick<ViewDraft, 'copy'> },
  key: string,
): string | undefined => state.view.copy[key] ?? plainText(state.messages?.messages[key]);

export type Check = 'checking' | 'checked' | 'failed';
/**
 * The offer to assign a published record page or form (R16, spec p8/38 R9-R11): `none` while it is
 * closed, `failed` when at least one choice was refused (the view stays published).
 */
export type Assigning = 'none' | 'offered' | 'assigning' | 'failed';

/** Where the stored view may be used: the assignments of its slot, collection and area. */
export interface Usage extends RecordPage {
  readonly rows: readonly Assignment[];
  /** The profiles a page can be for; empty when the caller may not read them (spec p8/38 R15). */
  readonly profiles: readonly string[];
  /** The display names of the views the rows show, by name. */
  readonly views: Readonly<Record<string, string>>;
}

/** A choice the server refused, with its detail (spec p8/38 R10). */
export interface AssignFailure {
  readonly profile: Audience;
  readonly detail: string | null;
}

/** Whom the published view is shown to: the active rows that name it, everyone first. */
export const shownTo = (usage: Usage, view: string): readonly Audience[] =>
  usage.rows
    .filter((row) => row.active && viewOf(row) === view)
    .map((row) => row.profile)
    .sort((a, b) => (a ?? '').localeCompare(b ?? ''));
export type Panel = 'page' | 'history' | null;

export interface BuilderState {
  readonly phase: 'loading' | 'ready' | 'missing' | 'failed';
  readonly row: ViewRow | null;
  /** The draft. */
  readonly view: ViewDraft;
  /** Whether the draft differs from what is stored. */
  readonly dirty: boolean;
  readonly catalog: readonly Descriptor[];
  readonly selected: string | null;
  readonly diagnostics: readonly Diagnostic[];
  readonly check: Check;
  readonly saving: boolean;
  /** The words of the save under way, or of the one that met another version, are written (R8a). */
  readonly wordsSaved: boolean;
  /** Set after a publish, until the next edit (R19). */
  readonly published: boolean;
  readonly previewing: boolean;
  readonly panel: Panel;
  /** The upgrade under review (R18): nothing changes until the author applies it. Its diagnostics are the server's; null until it answers. */
  readonly upgrade: (ViewUpgradePreview & { readonly diagnostics: readonly Diagnostic[] | null }) | null;
  readonly announcement: string;
  /** The message key of the last refused write, for a toast. */
  readonly refusal: string | null;
  /** The author's message catalog as the builder read it; null when it could not be, and copy is then not editable. */
  readonly messages: MessageCatalog | null;
  /** A refused copy write, by message key: the server's detail, or null for the generic text. */
  readonly copyErrors: Readonly<Record<string, string | null>>;
  /** The collection the view is the record page or record form of (R16), or null. */
  readonly recordCollection: string | null;
  /** Which of the two it is, with its blocks and slot; null with no collection. */
  readonly recordKind: PageKind | null;
  /** The record the stage previews, whose values the field binder shows (kn-dev spec p8/40 R15). */
  readonly previewRecord: FieldSample | null;
  /** That collection's schema, for its fields; null until read, or when it cannot be. */
  readonly schema: CollectionSchema | null;
  /**
   * Who sees the published record view (spec p8/38 R11): `null` while there is none to show or it
   * is being read, `'failed'` when it could not be.
   */
  readonly usage: Usage | 'failed' | null;
  readonly assigning: Assigning;
  /** Whom Assign writes a row for: everyone (`null`), or profiles. */
  readonly audience: readonly Audience[];
  readonly assignFailures: readonly AssignFailure[];
}

export const VALIDATION_DEBOUNCE_MS = 400;

const NO_DEFINITION: ViewDefinition = { schemaVersion: 1, state: {}, sources: {}, actions: {}, nodes: [] };
const NO_ROW: ViewRow = {
  id: '',
  name: '',
  area: 'app',
  published: false,
  displayName: '',
  description: null,
  requiredPermission: null,
  offeredToAgents: false,
  definition: NO_DEFINITION,
  etag: null,
};

const draftOf = (stored: ViewRow, copy: ViewDraft['copy']): ViewDraft => ({
  displayName: stored.displayName,
  description: stored.description,
  requiredPermission: stored.requiredPermission,
  offeredToAgents: stored.offeredToAgents,
  definition: stored.definition,
  copy,
  stored,
});

/** A word the server refused: it shows at its field, and the view is not written. */
class WordsRefused extends Error {}

/** Where the builder keeps its draft, and for whom (spec p8/45 R3). */
export interface DraftPlace {
  readonly storage: NonNullable<BlocksEditing['drafts']> | null;
  readonly user: string;
}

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
    offeredToAgents: a.offeredToAgents === true,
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

export class BuilderStore {
  private value: BuilderState = {
    phase: 'loading',
    row: null,
    view: draftOf(NO_ROW, {}),
    dirty: false,
    catalog: [],
    selected: null,
    diagnostics: [],
    check: 'checking',
    saving: false,
    wordsSaved: false,
    published: false,
    previewing: false,
    panel: null,
    upgrade: null,
    announcement: '',
    refusal: null,
    messages: null,
    copyErrors: {},
    recordCollection: null,
    previewRecord: null,
    recordKind: null,
    schema: null,
    usage: null,
    assigning: 'none',
    audience: [null],
    assignFailures: [],
  };
  private readonly listeners = new Set<() => void>();
  private timer: unknown;
  /** The newest validation asked for: an older answer is dropped (R9). */
  private asked = 0;
  /** The newest usage read asked for: an older answer is dropped. */
  private usageAsked = 0;
  private usageRead: Promise<void> = Promise.resolve();
  private editing: EditSession<ViewDraft> | null = null;
  private unfollow: () => void = () => undefined;
  /** What the save under way does to `published`: undefined leaves it. */
  private publishing: boolean | undefined;

  constructor(
    private readonly api: ApiClient,
    private readonly viewName: string,
    private readonly timers: Timers = BROWSER_TIMERS,
    private readonly place: DraftPlace = { storage: null, user: '' },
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

  /** Null until the view is loaded. */
  get session(): EditSession<ViewDraft> | null {
    return this.editing;
  }

  get definition(): ViewDefinition {
    return this.value.view.definition;
  }

  /** Whether publish is open: the newest answer is in, with no error (R10). */
  publishable(state: BuilderState = this.value): boolean {
    return state.check === 'checked' && !state.diagnostics.some((item) => item.severity === 'error');
  }

  async load(): Promise<void> {
    try {
      // The message catalog is not needed to edit structure: without it, a `$message` prop shows
      // its key and its copy is not editable.
      const [row, catalog, messages] = await Promise.all([
        this.readRow(),
        this.readCatalog(),
        this.readMessages().catch(() => null),
      ]);
      if (row === null) {
        this.set({ phase: 'missing' });
        return;
      }
      this.set({ catalog, messages });
      this.open(row);
      this.set({ phase: 'ready' });
    } catch {
      this.set({ phase: 'failed' });
    }
  }

  private open(row: ViewRow): void {
    const session = new EditSession<ViewDraft>(
      { port: this.port(row.id), storage: this.place.storage, now: () => this.timers.now() },
      { value: draftOf(row, {}), etag: row.etag },
      { key: draftKey('view', row.id, this.place.user) },
    );
    this.unfollow();
    this.editing = session;
    this.unfollow = session.subscribe(() => this.followed(session));
    this.followed(session);
  }

  /** The session moved: by an edit, undo, a draft taken up, a save or somebody else's version. */
  private followed(session: EditSession<ViewDraft>): void {
    const before = this.value;
    const view = session.present;
    const row = session.state.base?.stored ?? null;
    const { selected } = before;
    this.set({
      view,
      row,
      dirty: session.dirty,
      saving: session.state.saving,
      ...(view === before.view ? {} : { published: false }),
      ...(selected !== null && locate(view.definition, selected) === undefined ? { selected: null } : {}),
    });
    if (view.definition !== before.view.definition) {
      this.followRecordPage();
      this.validate();
    }
    if (row !== before.row) this.usageRead = this.loadUsage();
  }

  /**
   * How a view is read and saved (R12, spec p8/45 R8a). The words are rows of their own and go first,
   * so a view never goes live naming copy that is not written yet; but not before the view is known to
   * be the version they were written for. A refused word stops the save, so the author fixes one field
   * and saves again; the words that were written stay written.
   */
  private port(id: string): SessionPort<ViewDraft> {
    const path = `/api/ui-views/${id}` as const;
    const word = ({ copy }: ViewDraft, key: string): string | undefined =>
      copyText({ messages: this.value.messages, view: { copy } }, key);
    const read = async (): Promise<ViewRow> => {
      const one = await this.api.get<{ readonly data: Resource }>(path);
      return rowOf(one.data.data, one.etag);
    };
    return {
      load: async () => {
        const row = await read();
        // The words of the last save are written whatever became of the view.
        return { value: draftOf(row, this.editing?.state.base?.copy ?? {}), etag: row.etag };
      },
      changed: (now, base) => {
        const view = changedMembers(now, base, ['copy', 'stored']);
        const copy = Object.fromEntries(
          [...new Set([...Object.keys(now.copy), ...Object.keys(base.copy)])]
            .filter((key) => word(now, key) !== word(base, key))
            .map((key) => [key, word(now, key) ?? '']),
        );
        return Object.keys(copy).length === 0 ? view : { ...view, copy };
      },
      merge: (onto, { copy, ...changes }) => ({
        ...onto,
        ...changes,
        copy: copy === undefined ? onto.copy : { ...onto.copy, ...copy },
      }),
      save: async ({ changes: { copy, stored: _stored, ...changes }, value, etag, extra }) => {
        if (copy !== undefined) {
          if ((await read()).etag !== etag) throw new StaleWrite();
          await this.saveWords(copy, value.stored.area);
          this.set({ wordsSaved: true });
        }
        const attributes = { ...changes, ...(extra as { readonly published: boolean } | undefined) };
        if (Object.keys(attributes).length === 0) return { value, etag };
        const reply = await this.api.patch<{ readonly data: Resource }>(
          path,
          { data: { type: 'ui-views', id, attributes } },
          etag === null ? {} : { ifMatch: etag },
        );
        // The author's own definition stays, so the canvas keeps its nodes.
        const stored = { ...rowOf(reply.data.data, reply.etag), definition: value.definition };
        return { value: draftOf(stored, value.copy), etag: reply.etag };
      },
    };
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

  /**
   * One committed edit of the definition: undoable, and checked by the server. An announced edit is
   * one whole act and its own undo step; only the unannounced ones, a field typed in, merge (R11).
   */
  edit(change: (definition: ViewDefinition) => ViewDefinition, announcement = ''): void {
    const definition = change(this.definition);
    if (definition === this.definition) {
      return;
    }
    this.editing?.edit((view) => ({ ...view, definition }), announcement !== '');
    this.set({ announcement });
  }

  setPage(page: PageFields): void {
    this.editing?.edit((view) => ({ ...view, ...page }));
  }

  select(selected: string | null): void {
    if (selected !== this.value.selected) {
      this.set({ selected });
    }
  }

  setPreviewRecord(previewRecord: FieldSample | null): void {
    this.set({ previewRecord });
  }

  setPanel(panel: Panel): void {
    this.set({ panel });
  }

  /** Shows an upgrade for review, or closes it with null. */
  async reviewUpgrade(preview: ViewUpgradePreview | null): Promise<void> {
    if (preview === null) {
      this.set({ upgrade: null });
      return;
    }
    const upgrade = { ...preview, diagnostics: null };
    this.set({ upgrade });
    // Without an answer the review shows the definition alone: an applied upgrade is checked again as an edit.
    const diagnostics = await this.judged(preview.definition).catch(() => null);
    if (this.value.upgrade === upgrade) {
      this.set({ upgrade: { ...upgrade, diagnostics } });
    }
  }

  setPreviewing(previewing: boolean): void {
    this.set({ previewing });
  }

  copyText(key: string, state: BuilderState = this.value): string | undefined {
    return copyText(state, key);
  }

  /** Edits a message's text in place; the binding is untouched, and the next save writes it. */
  setCopy(key: string, text: string): void {
    const { [key]: _old, ...errors } = this.value.copyErrors;
    this.set({ copyErrors: errors });
    this.editing?.edit((view) => ({ ...view, copy: { ...view.copy, [key]: text } }));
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

  /** What the server finds in `definition`, as this view published. */
  private async judged(definition: ViewDefinition): Promise<readonly Diagnostic[]> {
    const reply = await this.api.post<{
      readonly data: { readonly attributes: { readonly diagnostics: readonly Diagnostic[] } };
    }>('/api/ui-view-validations', {
      data: {
        type: 'view-validations',
        attributes: { definition, published: true, area: this.value.row?.area ?? 'app' },
      },
    });
    return reply.data.data.attributes.diagnostics;
  }

  private async ask(ticket: number): Promise<void> {
    try {
      const diagnostics = await this.judged(this.definition);
      if (ticket === this.asked) {
        this.set({ check: 'checked', diagnostics });
      }
    } catch {
      if (ticket === this.asked) {
        this.set({ check: 'failed' });
      }
    }
  }

  /** Saves what changed (R12); `published` rides in the view's one write (R14). */
  async save(published?: boolean): Promise<void> {
    if (this.editing === null || this.value.saving) {
      return;
    }
    this.set({ refusal: null, wordsSaved: false, copyErrors: {} });
    this.publishing = published;
    await this.ended(await this.editing.save(published === undefined ? undefined : { published }));
  }

  /** After a save, or after the author chose theirs over another version. */
  async ended(outcome: Outcome): Promise<void> {
    const published = this.publishing;
    if (outcome === 'refused' && !(this.editing?.state.refusal?.error instanceof WordsRefused)) {
      this.set({ refusal: 'core.builder.saveRefused' });
    }
    if (outcome !== 'saved') {
      return;
    }
    this.set({ published: published === true });
    if (published === false) {
      this.closeOffer();
    }
    await this.usageRead;
    if (published === true) {
      this.offerIfUnused();
    }
  }

  /**
   * Writes each edited message as the `ui-messages` row of the author's locale: a `PATCH` of the
   * row when the key has one in that locale, else a new locale variant in the view's area.
   */
  private async saveWords(copy: ViewDraft['copy'], area: ViewRow['area']): Promise<void> {
    const { messages } = this.value;
    if (messages === null) {
      // A kept draft's words, in a tab that could not read the catalog they belong to.
      throw new Error('the message catalog was not read');
    }
    const rows = records(this.api, 'ui-messages');
    let refused = false;
    for (const [key, text] of Object.entries(copy)) {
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
        this.editing?.settle({ copy: { [key]: text } });
      } catch (error) {
        refused = true;
        this.set({ copyErrors: { ...this.value.copyErrors, [key]: refusalDetail(error) } });
      }
    }
    if (refused) {
      throw new WordsRefused();
    }
  }

  /**
   * Reads who sees the stored view, while it is a published record page or form (spec p8/38 R11).
   * The stored definition decides, not the draft: it is the one a row would show.
   */
  private async loadUsage(): Promise<void> {
    this.usageAsked += 1;
    const ticket = this.usageAsked;
    const { row } = this.value;
    const page = row?.published === true ? recordPageOf(row.definition) : null;
    if (row === null || page === null) {
      this.set({ usage: null });
      return;
    }
    let usage: Usage | 'failed';
    try {
      const [rows, profiles] = await Promise.all([
        assignmentsOf(this.api, page.collection, { area: row.area, slot: page.kind.slot }),
        // A caller who may not read profiles is offered everyone only (R15).
        profileNames(this.api).catch((): readonly string[] => []),
      ]);
      const names = rows.map(viewOf).filter((name): name is string => name !== null && name !== row.name);
      // Only names: without them a choice shows the view's own name.
      const views = names.length === 0 ? {} : await viewDisplayNames(this.api, names).catch(() => ({}));
      usage = { ...page, rows, profiles, views };
    } catch {
      usage = 'failed';
    }
    if (ticket === this.usageAsked) {
      this.set({ usage });
    }
  }

  private closeOffer(): void {
    this.set({ assigning: 'none', audience: [null], assignFailures: [] });
  }

  /**
   * After a record view's publish (R16): offers to assign it while nobody sees it. One a profile
   * already has is not offered to everyone unasked. A failed read offers it anyway; assigning answers.
   */
  private offerIfUnused(): void {
    const { row, usage } = this.value;
    if (row !== null && usage !== null && (usage === 'failed' || shownTo(usage, row.name).length === 0)) {
      this.set({ assigning: 'offered' });
    }
  }

  /** Opens or closes the offer from the bar, without a publish (spec p8/38 R11). */
  toggleOffer(): void {
    const { assigning, usage } = this.value;
    if (assigning === 'assigning') {
      return;
    }
    if (assigning !== 'none') {
      this.closeOffer();
      return;
    }
    this.set({ assigning: 'offered' });
    if (usage === 'failed') {
      void this.loadUsage();
    }
  }

  setAudience(audience: readonly Audience[]): void {
    this.set({ audience });
  }

  /**
   * Assigns the published record view for each choice, one after another, in the view's area (spec
   * p8/38 R9). The view's write came first, so a refusal here leaves it published, and says so
   * (R16). The finished choices stay; the refused ones stay chosen, so Assign retries only those (R10).
   */
  async assign(): Promise<boolean> {
    const { row, usage, assigning, audience } = this.value;
    const page = row === null ? null : recordPageOf(row.definition);
    if (row?.published !== true || page === null || assigning === 'assigning' || audience.length === 0) {
      return false;
    }
    this.set({ assigning: 'assigning', assignFailures: [] });
    const failures: AssignFailure[] = [];
    for (const profile of audience) {
      const current = usage === null || usage === 'failed' ? null : assignmentFor(usage.rows, profile);
      if (current?.active === true && viewOf(current) === row.name) {
        continue;
      }
      try {
        await assignRecordPage(this.api, page.collection, row.name, row.area, page.kind.slot, profile);
      } catch (error) {
        failures.push({ profile, detail: refusalDetail(error) });
      }
    }
    await this.loadUsage();
    if (failures.length === 0) {
      this.closeOffer();
      return true;
    }
    this.set({ assigning: 'failed', assignFailures: failures, audience: failures.map((item) => item.profile) });
    return false;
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

  dispose(): void {
    this.unfollow();
    this.timers.clearTimeout(this.timer);
    this.asked += 1;
    this.usageAsked += 1;
  }
}
