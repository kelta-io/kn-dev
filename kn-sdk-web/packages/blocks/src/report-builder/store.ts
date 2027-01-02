// The state of one open builder (kn-dev spec p11/04). React draws it and the tests drive it; it has no
// DOM, no React and no timer of its own (R36).
import { redo, undo } from '../design/history.ts';
import { NO_PICTURES, PagePictures, type PicturesState } from '../design/pages.ts';
import { type CatalogState, depthOf, knownFields, missingCards } from './catalog.ts';
import {
  canonical,
  type DraftStorage,
  draftKey,
  dropDraft,
  type History,
  type Kept,
  keepDraft,
  readDraft,
  sameWritten,
  startWriting,
  type Written,
  write,
} from './draft.ts';
import { sendable } from './filters.ts';
import { automaticBlocks, blocksOf, fitted, idsIn, namedPage, setLayout, withBlocks } from './layout.ts';
import type { NewMetric } from './metric-from-value.ts';
import { type ChipPlace, datasetAt, type Edit, type Refusal } from './model.ts';
import { breakBefore, PAGES_AT_ONCE, type PaperPages, type Printed } from './paper.ts';
import { type BuilderPort, isGone, isStale, type Loaded, NotEditable } from './port.ts';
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
  /** What the server has, as far as this tab knows; `null` for a report not saved yet. */
  readonly base: Written | null;
  readonly etag: string | null;
  /** Others may open the report (R3). */
  readonly shared: boolean;
  readonly history: History | null;
  readonly saving: boolean;
  /** When this tab last saved it. */
  readonly savedAt: number | null;
  /** A draft this tab kept from before, offered once. */
  readonly offered: Kept | null;
  /** Somebody saved another version meanwhile: what it says now. */
  readonly conflict: Loaded | null;
  /** The first save asks what the report is called. */
  readonly naming: boolean;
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
  base: null,
  etag: null,
  shared: false,
  history: null,
  saving: false,
  savedAt: null,
  offered: null,
  conflict: null,
  naming: false,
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

export class BuilderStore {
  private value: BuilderState = FIRST;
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
    this.runs.close();
    this.paper.close();
    this.listeners.clear();
  }

  // ---- what is being written ----

  get written(): Written | null {
    return this.value.history?.present ?? null;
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
    const { base } = this.value;
    const now = this.written;
    return now !== null && (base === null || !sameWritten(base, now));
  }

  /** Leaving would lose something: a report just started has nothing of this person's in it yet. */
  get atRisk(): boolean {
    return this.dirty && (this.value.base !== null || this.canUndo);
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
    return (this.value.history?.past.length ?? 0) > 0;
  }

  get canRedo(): boolean {
    return (this.value.history?.future.length ?? 0) > 0;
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
    const kept = readDraft(this.deps.storage, this.keyOf(loaded.id));
    const offered = kept !== null && !sameWritten(kept.written, loaded.written) ? kept : null;
    this.set({ id: loaded.id, base: loaded.written, etag: loaded.etag, shared: loaded.shared, offered });
    this.start(loaded.written);
  }

  /**
   * A new report from a definition: a source's start, or a draft's. What this tab kept of a new report
   * is offered beside it, so a reload of the same address loses nothing.
   */
  begin(written: Written): void {
    const kept = this.keptNew();
    const offered = kept !== null && !sameWritten(kept.written, written) ? kept : null;
    this.set({ id: null, base: null, etag: null, shared: false, offered });
    this.start(written);
  }

  /** Takes up the report this tab kept and never saved. */
  continueNew(): void {
    const kept = this.keptNew();
    if (kept === null) return;
    this.set({ id: null, base: null, etag: null, shared: false, offered: null });
    this.start(kept.written);
  }

  /** The draft this tab kept of a report never saved, if any. */
  keptNew(): Kept | null {
    return readDraft(this.deps.storage, this.keyOf(null));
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

  private start(written: Written): void {
    this.set({
      phase: 'ready',
      history: startWriting(written),
      dataset: written.definition.datasets[0]?.key ?? '',
      selected: null,
      block: null,
    });
    this.check(true);
    this.wanted();
  }

  /** Takes up the kept draft, as one step that can be undone, or leaves it. */
  resume(take: boolean): void {
    const { offered } = this.value;
    this.set({ offered: null });
    if (offered === null) return;
    if (take) this.step(offered.written, true);
    else dropDraft(this.deps.storage, this.keyOf(this.value.id));
  }

  // ---- editing ----

  private keyOf(id: string | null): string {
    return draftKey(id, this.deps.user);
  }

  private keep(): void {
    const now = this.written;
    if (now === null) return;
    const { id, base, etag } = this.value;
    if (this.dirty) keepDraft(this.deps.storage, this.keyOf(id), { written: now, base, etag });
    else dropDraft(this.deps.storage, this.keyOf(id));
  }

  private step(next: Written, whole: boolean): void {
    const { history } = this.value;
    if (history === null) return;
    this.set({ history: write(history, next, this.deps.timers.now(), whole), notice: null });
    this.settle();
  }

  /** After any change of the present: the check, the kept draft and what stands open. */
  private settle(): void {
    const report = this.report;
    if (report === null) return;
    if (datasetAt(report, this.value.dataset) === undefined) {
      this.set({ dataset: report.datasets[0]?.key ?? '', selected: null });
    }
    if (this.value.block !== null && !idsIn(blocksOf(report, this.lastChecked)).has(this.value.block)) {
      this.set({ block: null });
    }
    this.keep();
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
    this.back(undo, 'blocks.reportBuilder.undone');
  }

  redo(): void {
    this.back(redo, 'blocks.reportBuilder.redone');
  }

  private back(move: (history: History) => History, said: string): void {
    const { history } = this.value;
    if (history === null) return;
    const next = move(history);
    if (next === history) return;
    this.adding.clear();
    this.set({ history: next, notice: null });
    this.settle();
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
    const { history } = this.value;
    if (this.adding.size === 0 || history === null || checked === null || !checked.valid) return;
    const blocks = [...this.adding].flatMap((key) => (checked.blocks?.[key] ?? []) as unknown as Block[]);
    this.adding.clear();
    const definition = withBlocks(history.present.definition, blocks);
    this.set({ history: { ...history, present: { ...history.present, definition } } });
    this.settle();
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
    const now = this.written;
    if (now === null || this.value.saving || !this.dirty) return;
    const [error] = errorsOf(this.checked?.problems ?? []);
    if (error !== undefined) {
      this.reveal(error.pointer);
      this.warn(error.detail);
      return;
    }
    if (this.value.id === null) this.set({ naming: true });
    else await this.send(now, this.value.etag);
  }

  cancelNaming(): void {
    this.set({ naming: false });
  }

  /** The first save, or a copy: a private report of this person's. */
  async create(title: string, description: string | null): Promise<void> {
    const now = this.written;
    if (now === null || this.value.saving) return;
    const written = { title, description, definition: sendable(now.definition) };
    this.set({ saving: true });
    try {
      const before = this.keyOf(this.value.id);
      const loaded = await this.deps.port.create(written);
      dropDraft(this.deps.storage, before);
      this.set({ shared: false });
      this.saved(now, { ...loaded, written });
      this.deps.onSaved?.(loaded.id);
    } catch (error) {
      this.failed(error);
    }
  }

  private async send(now: Written, etag: string | null): Promise<void> {
    const { id, base } = this.value;
    if (id === null) return;
    const written = { ...now, definition: sendable(now.definition) };
    this.set({ saving: true });
    try {
      this.saved(now, await this.deps.port.update(id, etag, written));
    } catch (error) {
      if (!isStale(error)) {
        this.failed(error);
        return;
      }
      try {
        const theirs = await this.deps.port.load(id);
        this.set({ saving: false });
        // Something beside what this page edits changed: a share, a folder. Nothing is lost by saving.
        if (base !== null && sameWritten(theirs.written, base) && theirs.etag !== etag) {
          this.set({ etag: theirs.etag });
          await this.send(now, theirs.etag);
        } else this.set({ conflict: theirs });
      } catch (again) {
        this.failed(again);
      }
    }
  }

  private saved(sent: Written, loaded: Pick<Loaded, 'id' | 'etag' | 'written'>): void {
    const { history } = this.value;
    this.set({
      id: loaded.id,
      etag: loaded.etag,
      base: loaded.written,
      saving: false,
      naming: false,
      conflict: null,
      notice: null,
      savedAt: this.deps.timers.now(),
      // What was typed while it was saved stays, and is not saved yet.
      ...(history === null ? {} : { history: { ...history, at: Number.NEGATIVE_INFINITY } }),
    });
    this.tidy(sent, loaded.written);
    this.keep();
    this.say(this.deps.text('blocks.reportBuilder.status.saved'));
  }

  /** What was saved stands where nothing was typed since: a title just given, a filter without its unfinished part. */
  private tidy(sent: Written, written: Written): void {
    const { history } = this.value;
    if (history === null) return;
    const { present } = history;
    const stands = <K extends keyof Written>(name: K): Written[K] =>
      present[name] === sent[name] ? written[name] : present[name];
    const next = { title: stands('title'), description: stands('description'), definition: stands('definition') };
    this.set({ history: { ...history, present: next } });
  }

  private failed(error: unknown): void {
    const detail = (error as { detail?: unknown } | null)?.detail;
    this.set({ saving: false });
    this.warn(typeof detail === 'string' && detail !== '' ? detail : this.deps.text('blocks.reportBuilder.saveFailed'));
  }

  /** After a conflict: what the other saved, as one step that can be undone. */
  takeTheirs(): void {
    const { conflict } = this.value;
    if (conflict === null) return;
    this.set({ conflict: null, base: conflict.written, etag: conflict.etag });
    this.replace(conflict.written, this.deps.text('blocks.reportBuilder.conflict.taken'));
  }

  keepEditing(): void {
    this.set({ conflict: null });
  }

  /** Leaves the kept draft behind: the report is what the server has. */
  discard(): void {
    dropDraft(this.deps.storage, this.keyOf(this.value.id));
    const { base } = this.value;
    if (base !== null) this.replace(base, this.deps.text('blocks.reportBuilder.discarded'));
  }
}
