// The state of one open builder (kn-dev spec p11/04). React draws it and the tests drive it; it has no
// DOM, no React and no timer of its own (R36).
import type { DraftStorage } from '../context.tsx';
import { NO_PICTURES, PagePictures, type PicturesState } from '../design/pages.ts';
import { canonical, EditSession, type Outcome } from '../design/session.ts';
import { type CatalogState, depthOf, knownFields, missingCards } from './catalog.ts';
import { keptNew, reportKey, type Written } from './draft.ts';
import { sendable } from './filters.ts';
import { automaticBlocks, blocksOf, fitted, idsIn, namedPage, setLayout, withBlocks } from './layout.ts';
import type { NewMetric } from './metric-from-value.ts';
import { type ChipPlace, datasetAt, type Edit, type Refusal } from './model.ts';
import { breakBefore, PAGES_AT_ONCE, type PaperPages, type Printed } from './paper.ts';
import { type BuilderPort, isGone, type Loaded, NotEditable } from './port.ts';
import { errorsOf, repaired, type Spot, spotOf } from './problems.ts';
import { type RunState, Runs, type RunTimers } from './run.ts';
import type { Block, Card, CardField, Checked, Dataset, Fix, Report, Shape } from './types.ts';

export type Phase = 'start' | 'loading' | 'ready' | 'missing' | 'withheld' | 'readOnly' | 'failed';
export type Screen = 'data' | 'layout' | 'pdf';

/** What is open on the data screen's right side. */
export type Selected = { readonly kind: 'chip'; readonly place: ChipPlace } | { readonly kind: 'filters' } | null;

export interface BuilderState {
  readonly phase: Phase;
  readonly id: string | null;
  /** Others may open the report (R3). */
  readonly shared: boolean;
  /** What it is called is asked: at the first save, or of a copy. */
  readonly naming: 'first' | 'copy' | null;
  readonly screen: Screen;
  /** The open data set. */
  readonly dataset: string;
  readonly selected: Selected;
  /** The selected block. */
  readonly block: string | null;
  readonly search: string;
  readonly opened: ReadonlySet<string>;
  readonly cards: ReadonlyMap<string, Card>;
  /** Cards that could not be read; asked again when wanted again. */
  readonly failedCards: ReadonlySet<string>;
  readonly runs: RunState;
  /** The pages on the PDF screen. */
  readonly paper: PicturesState<PaperPages>;
  /** What was just done, said aloud. */
  readonly said: { readonly text: string; readonly n: number };
  /** Something to read: a refusal or a failure. Gone with the next edit. */
  readonly notice: { readonly text: string; readonly tone: 'danger' | 'info' } | null;
}

export interface BuilderDeps {
  readonly port: BuilderPort;
  readonly timers: RunTimers;
  /** The tab's storage; `null` keeps nothing. */
  readonly storage: DraftStorage | null;
  readonly user: string;
  /** `reports.max-path-depth`, when this client has it. */
  readonly depth?: unknown;
  /** The builder's words. */
  text(key: string, params?: Readonly<Record<string, string | number>>): string;
  /** A saved report got its address. */
  onSaved?(id: string): void;
}

const EMPTY_RUNS: RunState = {
  checked: null,
  of: null,
  checking: false,
  running: false,
  figures: null,
  current: false,
  manual: false,
  failure: null,
};

const FIRST: BuilderState = {
  phase: 'start',
  id: null,
  shared: false,
  naming: null,
  screen: 'data',
  dataset: '',
  selected: null,
  block: null,
  search: '',
  opened: new Set(),
  cards: new Map(),
  failedCards: new Set(),
  runs: EMPTY_RUNS,
  paper: NO_PICTURES,
  said: { text: '', n: 0 },
  notice: null,
};

/** What a save of a new report, or of a copy, says beside what is written. */
type Named = Pick<Written, 'title' | 'description'>;

export class BuilderStore {
  private value: BuilderState = FIRST;
  /** What is written, its undo steps and its draft (kn-dev spec p8/45); null until a report is open. */
  private editing: EditSession<Written> | null = null;
  private unfollow: () => void = () => undefined;
  /** What the screen was last settled for. */
  private settled: Written | null = null;
  /** An edit of this store's own is under way: a data set just added still waits for its blocks. */
  private own = false;
  private readonly listeners = new Set<() => void>();
  private readonly runs: Runs;
  private readonly paper: PagePictures<Printed, PaperPages>;
  /** Data sets just added, whose blocks join the page with the next good check (R21). */
  private readonly adding = new Set<string>();
  private readonly asked = new Set<string>();
  /** What the check was last asked about, by content: a new title asks nothing. */
  private sent = '';
  private closed = false;

  constructor(private readonly deps: BuilderDeps) {
    this.runs = new Runs(deps.port, deps.timers, () => this.ran());
    this.paper = new PagePictures({
      draw: (what, pages, signal) => deps.port.paper(what, pages, signal),
      timers: deps.timers,
      changed: () => this.set({ paper: this.paper.state }),
      atOnce: PAGES_AT_ONCE,
      when: 'open',
    });
  }

  get state(): BuilderState {
    return this.value;
  }

  readonly subscribe = (listener: () => void): (() => void) => {
    this.listeners.add(listener);
    return () => this.listeners.delete(listener);
  };

  private set(change: Partial<BuilderState>): void {
    if (this.closed) return;
    this.value = { ...this.value, ...change };
    for (const listener of this.listeners) listener();
  }

  close(): void {
    this.closed = true;
    this.unfollow();
    this.runs.close();
    this.paper.close();
    this.listeners.clear();
  }

  // ---- what is being written ----

  get session(): EditSession<Written> | null {
    return this.editing;
  }

  get written(): Written | null {
    return this.editing?.present ?? null;
  }

  get report(): Report | null {
    return this.written?.definition ?? null;
  }

  /** The open data set; the first when the open one is gone. */
  get dataset(): Dataset | undefined {
    const report = this.report;
    return report === null ? undefined : (datasetAt(report, this.value.dataset) ?? report.datasets[0]);
  }

  get dirty(): boolean {
    return this.editing?.dirty ?? false;
  }

  get saving(): boolean {
    return this.editing?.state.saving ?? false;
  }

  /** When this tab last saved it. */
  get savedAt(): number | null {
    return this.editing?.state.savedAt ?? null;
  }

  /** The last check that is about the report as it stands. */
  get checked(): Checked | null {
    const { checked, of } = this.value.runs;
    return checked !== null && of !== null && canonical(of) === this.sent ? checked : null;
  }

  /** The last check of any state of it: its words and shapes stay until new ones come. */
  get lastChecked(): Checked | null {
    return this.value.runs.checked;
  }

  shape(key: string): Shape | undefined {
    return this.lastChecked?.datasets.find((shape) => shape.key === key);
  }

  get canUndo(): boolean {
    return this.editing?.canUndo ?? false;
  }

  get canRedo(): boolean {
    return this.editing?.canRedo ?? false;
  }

  // ---- opening ----

  async open(id: string): Promise<void> {
    this.set({ phase: 'loading' });
    try {
      this.opened(await this.deps.port.load(id));
    } catch (error) {
      const phase = error instanceof NotEditable ? error.reason : isGone(error) ? 'missing' : 'failed';
      this.set({ phase });
    }
  }

  private opened(loaded: Loaded): void {
    if (!loaded.actions.includes('edit')) {
      this.set({ phase: 'readOnly' });
      return;
    }
    this.set({ id: loaded.id, shared: loaded.shared });
    this.start(loaded.written, loaded.etag);
  }

  /**
   * A new report from a definition: a source's start, or a draft's. What this tab kept of a new report
   * is offered beside it, so a reload of the same address loses nothing.
   */
  begin(written: Written): void {
    this.set({ id: null, shared: false });
    this.start(written, null);
  }

  /** Takes up the report this tab kept and never saved. */
  continueNew(): void {
    const kept = this.keptNew();
    if (kept !== null) this.begin(kept);
  }

  /** The report this tab kept and never saved, if any. */
  keptNew(): Written | null {
    return keptNew(this.deps.storage, this.deps.user);
  }

  /** Begins a new report with what a source gives; one that gives nothing leaves the question open (R2). */
  async startFrom(read: (signal: AbortSignal) => Promise<Report | null>): Promise<void> {
    this.set({ phase: 'loading', notice: null });
    try {
      const definition = await read(new AbortController().signal);
      if (definition !== null) {
        this.begin({ title: '', description: null, definition });
        return;
      }
      this.set({ phase: 'start' });
      this.warn(this.deps.text('blocks.reportBuilder.start.gone'));
    } catch (error) {
      this.set({ phase: 'start' });
      this.warn(this.deps.text(`blocks.reportBuilder.start.${isGone(error) ? 'gone' : 'failed'}`));
    }
  }

  /**
   * Takes up a draft of the model's (R5): over the open report as one step, else as a new report.
   */
  async takeDraft(id: string): Promise<void> {
    const open = this.value.phase === 'ready';
    if (!open) {
      if (this.value.phase !== 'start') return;
      this.set({ phase: 'loading' });
    }
    try {
      const { title, definition } = await this.deps.port.draft(id);
      const { written } = this;
      if (definition !== undefined) {
        if (open && written !== null) this.replace({ ...written, definition });
        else this.begin({ title: title ?? '', description: null, definition });
        return;
      }
    } catch {
      // Gone, or not this person's: said below.
    }
    if (!open) this.set({ phase: 'start' });
    this.warn(this.deps.text('blocks.reportBuilder.ask.gone'));
  }

  private start(written: Written, etag: string | null): void {
    const { deps } = this;
    const { id } = this.value;
    const session = new EditSession<Written>(
      {
        port: {
          load: async () => {
            const loaded = await deps.port.load(this.value.id as string);
            this.set({ shared: loaded.shared });
            return { value: loaded.written, etag: loaded.etag };
          },
          save: async ({ value, etag, extra }) => {
            const sent = { ...value, definition: sendable(value.definition) };
            if (extra !== undefined) {
              const named = { ...sent, ...(extra as Named) };
              const made = await deps.port.create(named);
              this.set({ id: made.id, shared: false });
              return { value: named, etag: made.etag, key: reportKey(made.id, deps.user) };
            }
            const saved = await deps.port.update(this.value.id as string, etag, sent);
            return { value: saved.written, etag: saved.etag };
          },
        },
        storage: deps.storage,
        now: () => deps.timers.now(),
      },
      { value: written, etag },
      { key: reportKey(id, deps.user), isNew: id === null },
    );
    this.unfollow();
    this.editing = session;
    this.settled = written;
    this.unfollow = session.subscribe(() => this.followed());
    this.set({
      phase: 'ready',
      dataset: written.definition.datasets[0]?.key ?? '',
      selected: null,
      block: null,
    });
    this.check(true);
    this.wanted();
  }

  /** The session moved: by an edit here, or by undo, a draft taken up or somebody else's version. */
  private followed(): void {
    this.set({});
    const now = this.written;
    if (now === this.settled) return;
    this.settled = now;
    if (!this.own) this.adding.clear();
    this.settle();
  }

  // ---- editing ----

  private step(next: Written, whole: boolean): void {
    this.set({ notice: null });
    this.own = true;
    this.editing?.edit(next, whole);
    this.own = false;
  }

  /** After any change of what is written: the check and what stands open. */
  private settle(): void {
    const report = this.report;
    if (report === null) return;
    if (datasetAt(report, this.value.dataset) === undefined) {
      this.set({ dataset: report.datasets[0]?.key ?? '', selected: null });
    }
    if (this.value.block !== null && !idsIn(blocksOf(report, this.lastChecked)).has(this.value.block)) {
      this.set({ block: null });
    }
    this.check();
    this.wanted();
  }

  /** One edit of the definition; `whole` is always a step of its own. */
  edit(change: (report: Report) => Report, options: { readonly whole?: boolean; readonly say?: string } = {}): void {
    const now = this.written;
    if (now === null) return;
    const definition = fitted(change(now.definition));
    if (definition !== now.definition) this.step({ ...now, definition }, options.whole ?? true);
    if (options.say !== undefined) this.say(options.say);
  }

  /** An edit that may be refused: the reason is said, and nothing changes. Answers whether it was done. */
  attempt(change: (report: Report) => Edit, say?: string): boolean {
    const report = this.report;
    if (report === null) return false;
    const edit = change(report);
    if (edit.refused !== undefined) {
      this.refuse(edit.refused);
      return false;
    }
    this.edit(() => edit.report, say === undefined ? {} : { say });
    return true;
  }

  refuse(reason: Refusal): void {
    this.warn(this.deps.text(`blocks.reportBuilder.refused.${reason}`));
  }

  warn(text: string): void {
    this.set({ notice: { text, tone: 'danger' } });
    this.say(text);
  }

  /** Something to read that is no refusal: what an edit took with it. */
  tell(text: string): void {
    this.set({ notice: { text, tone: 'info' } });
    this.say(text);
  }

  say(text: string): void {
    this.set({ said: { text, n: this.value.said.n + 1 } });
  }

  dismiss(): void {
    this.set({ notice: null });
  }

  /** A way out of a problem (R19), written for the definition the check was asked about. */
  repair(fix: Fix): void {
    const report = this.report;
    const next = report === null ? null : repaired(sendable(report), fix);
    if (next !== null) this.edit(() => next, { say: fix.label });
  }

  rename(title: string): void {
    const now = this.written;
    if (now !== null) this.step({ ...now, title }, false);
  }

  describe(description: string): void {
    const now = this.written;
    if (now !== null) this.step({ ...now, description: description === '' ? null : description }, false);
  }

  /** Puts another whole state in: an older version, or what the model made. */
  replace(next: Written, say?: string): void {
    this.adding.clear();
    this.step(next, true);
    if (say !== undefined) this.say(say);
  }

  undo(): void {
    this.back('undo', 'blocks.reportBuilder.undone');
  }

  redo(): void {
    this.back('redo', 'blocks.reportBuilder.redone');
  }

  private back(move: 'undo' | 'redo', said: string): void {
    const before = this.written;
    this.editing?.[move]();
    if (this.written === before) return;
    this.set({ notice: null });
    this.say(this.deps.text(said));
  }

  // ---- data sets ----

  /** Opens a data set just added; its blocks join a page that is arranged by hand. */
  added(key: string): void {
    if (this.report?.layout !== undefined) this.adding.add(key);
    this.show(key);
    this.followAdded();
  }

  show(key: string): void {
    this.set({ dataset: key, selected: null, search: '' });
    this.aim();
    this.wanted();
  }

  select(selected: Selected): void {
    this.set({ selected });
  }

  go(screen: Screen): void {
    this.set({ screen });
    this.aim();
    this.print();
  }

  /** The data screen runs its data set; the page on the layout screen runs itself. */
  private aim(): void {
    this.runs.show(this.value.screen === 'data' ? (this.dataset?.key ?? null) : null);
  }

  /** The pages of the report as it stands, while the PDF screen is open. */
  private print(): void {
    const now = this.written;
    const open = this.value.screen === 'pdf' && now !== null;
    this.paper.want(
      open ? { title: now.title, definition: sendable(now.definition) } : null,
      this.checked?.valid === true,
    );
  }

  turnPage(first: number): void {
    this.paper.turn(first);
  }

  drawAgain(): void {
    this.paper.again();
  }

  runNow(): void {
    this.runs.runNow();
  }

  /** Takes the reader of a problem to what it is about. */
  reveal(pointer: string): Spot {
    const report = this.report;
    const spot: Spot = report === null ? { kind: 'report' } : spotOf(report, pointer);
    if (spot.kind === 'block') {
      this.go('layout');
      this.choose(spot.block);
    } else if (spot.kind !== 'report') {
      this.go('data');
      if (spot.kind !== 'parameter') this.show(spot.dataset);
      if (spot.kind === 'chip') this.select({ kind: 'chip', place: spot });
      if (spot.kind === 'filter' || spot.kind === 'parameter') this.select({ kind: 'filters' });
    }
    return spot;
  }

  // ---- what there is (R10) ----

  catalog(): CatalogState | null {
    const dataset = this.dataset as { collection?: string } | undefined;
    const card = dataset?.collection === undefined ? undefined : this.value.cards.get(dataset.collection);
    if (card === undefined) return null;
    const { cards, opened, search } = this.value;
    return { card, cards, opened, search, depth: depthOf(this.deps.depth) };
  }

  fields(): readonly CardField[] {
    const catalog = this.catalog();
    return catalog === null ? [] : knownFields(catalog);
  }

  search(text: string): void {
    this.set({ search: text });
  }

  toggle(path: string): void {
    const opened = new Set(this.value.opened);
    if (!opened.delete(path)) opened.add(path);
    this.set({ opened });
    this.wanted();
  }

  /** Reads the cards the screen needs and does not have. */
  private wanted(): void {
    const dataset = this.dataset as { collection?: string } | undefined;
    const catalog = this.catalog();
    const names = [
      ...(dataset?.collection === undefined || catalog !== null ? [] : [dataset.collection]),
      ...(catalog === null ? [] : missingCards(catalog)),
    ];
    for (const name of names) void this.read(name);
  }

  async read(collection: string): Promise<Card | null> {
    const has = this.value.cards.get(collection);
    if (has !== undefined) return has;
    if (this.asked.has(collection)) return null;
    this.asked.add(collection);
    try {
      const card = await this.deps.port.card(collection);
      const failedCards = new Set(this.value.failedCards);
      failedCards.delete(collection);
      this.set({ cards: new Map(this.value.cards).set(collection, card), failedCards });
      this.wanted();
      return card;
    } catch {
      this.set({ failedCards: new Set(this.value.failedCards).add(collection) });
      return null;
    } finally {
      this.asked.delete(collection);
    }
  }

  /** Adds a metric (kn-dev spec p11/07 R14), and reads its collection's card again: that lists it from now on. */
  async saveMetric(metric: NewMetric): Promise<void> {
    await this.deps.port.createMetric(metric);
    try {
      const card = await this.deps.port.card(metric.collection);
      this.set({ cards: new Map(this.value.cards).set(metric.collection, card) });
    } catch {
      // It is saved all the same; the list shows it when the builder is opened again.
    }
  }

  // ---- checks and runs (R18, R21) ----

  private check(atOnce = false): void {
    const report = this.report;
    if (report === null) return;
    const definition = sendable(report);
    const sent = canonical(definition);
    if (sent !== this.sent) {
      this.sent = sent;
      this.runs.edited(definition, atOnce);
    }
    this.aim();
    this.print();
  }

  private ran(): void {
    this.set({ runs: this.runs.state });
    this.followAdded();
    this.print();
  }

  /** The blocks of a data set just added, once a check made them: part of the step that added it. */
  private followAdded(): void {
    const { checked } = this;
    if (this.adding.size === 0 || this.editing === null || checked === null || !checked.valid) return;
    const blocks = [...this.adding].flatMap((key) => (checked.blocks?.[key] ?? []) as unknown as Block[]);
    this.adding.clear();
    this.editing.amend((now) => ({ ...now, definition: withBlocks(now.definition, blocks) }));
  }

  /** What the checker says of an edit that is not done yet: a calculated value while it is written (R15). */
  async judge(definition: Report, signal: AbortSignal): Promise<Checked> {
    return this.deps.port.check(sendable(definition), signal);
  }

  // ---- the page (R20, R21) ----

  choose(block: string | null): void {
    this.set({ block });
  }

  /** The blocks as they stand, the automatic ones of a page nobody arranged. */
  get blocks(): readonly Block[] {
    const report = this.report;
    return report === null ? [] : blocksOf(report, this.lastChecked);
  }

  get automatic(): boolean {
    return this.report?.layout === undefined;
  }

  /** An edit of the blocks. The first one writes the automatic ones into the report, and says so. */
  arrange(
    change: (blocks: readonly Block[]) => readonly Block[],
    options: { whole?: boolean; say?: string } = {},
  ): void {
    const first = this.automatic;
    const { lastChecked } = this;
    if (first && lastChecked?.blocks === undefined) return;
    const before = this.blocks;
    const after = change(before);
    if (after === before) return;
    this.edit((report) => setLayout(report, after), {
      whole: first || (options.whole ?? true),
      ...(options.say === undefined ? {} : { say: options.say }),
    });
    if (first) this.tell(this.deps.text('blocks.reportBuilder.layout.taken'));
  }

  /** Starts a new page with a block, or no longer (kn-dev spec p11/05 R28). Automatic blocks are written down first. */
  startPage(block: string, on: boolean, say: string): void {
    const first = this.automatic;
    if (first && this.lastChecked?.blocks === undefined) return;
    const { blocks } = this;
    this.edit((report) => breakBefore(first ? setLayout(report, blocks) : report, block, on), { say });
    if (first) this.tell(this.deps.text('blocks.reportBuilder.layout.taken'));
  }

  arrangeAutomatically(): void {
    this.adding.clear();
    this.choose(null);
    this.edit((report) => setLayout(report, null), {
      say: this.deps.text('blocks.reportBuilder.layout.automaticAgain'),
    });
  }

  /** The page of the last good check as the stage draws it, with the definition it is of. */
  page(): { readonly page: unknown; readonly definition: Report } | null {
    const { checked, of } = this.value.runs;
    const now = this.written;
    if (checked?.page === undefined || of === null || now === null) return null;
    const page = of.layout === undefined ? namedPage(checked.page, automaticBlocks(of, checked)) : checked.page;
    return {
      page: { ...(page as object), title: now.title, description: now.description, actions: [] },
      definition: of,
    };
  }

  // ---- saving (R3) ----

  /** Saves what is written; a report not saved yet is asked for its title first. */
  async save(): Promise<void> {
    if (this.editing === null || this.saving || !this.dirty) return;
    const [error] = errorsOf(this.checked?.problems ?? []);
    if (error !== undefined) {
      this.reveal(error.pointer);
      this.warn(error.detail);
      return;
    }
    if (this.value.id === null) this.set({ naming: 'first' });
    else this.ended(await this.editing.save());
  }

  /** In place of saving over somebody else's version: a report of this person's own (R3). */
  copy(): void {
    this.editing?.keepEditing();
    this.set({ naming: 'copy' });
  }

  cancelNaming(): void {
    this.set({ naming: null });
  }

  /** The first save, or a copy: a private report of this person's. */
  async create(title: string, description: string | null): Promise<void> {
    if (this.editing === null || this.saving) return;
    const outcome = await this.editing.save({ title, description } satisfies Named);
    this.ended(outcome);
    if (outcome === 'saved') this.deps.onSaved?.(this.value.id as string);
  }

  /** Says how a save ended; a conflict is asked about. */
  private ended(outcome: Outcome): void {
    if (outcome === 'saved') {
      this.set({ naming: null, notice: null });
      this.say(this.deps.text('blocks.reportBuilder.status.saved'));
    } else if (outcome === 'refused') {
      const detail = (this.editing?.state.refusal?.error as { detail?: unknown } | null)?.detail;
      this.warn(
        typeof detail === 'string' && detail !== '' ? detail : this.deps.text('blocks.reportBuilder.saveFailed'),
      );
    }
  }
}
