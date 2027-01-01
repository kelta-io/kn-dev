// When the builder asks the server (kn-dev spec p11/04 R18): a check a moment after a change, then a run
// of the open data set when its own data changed, and no run on its own once runs are slow.
import { dataPart } from './model.ts';
import type { Checked, Report, Result, ResultDataset } from './types.ts';

/** A change is checked this long after the last one. */
export const CHECK_AFTER_MS = 400;
/** A run that takes longer waits for the Run button from then on. */
export const SLOW_MS = 3000;

export interface RunTimers {
  now(): number;
  set(run: () => void, ms: number): unknown;
  clear(handle: unknown): void;
}

export interface RunPort {
  check(definition: Report, signal: AbortSignal): Promise<Checked>;
  preview(definition: Report, dataset: string, signal: AbortSignal): Promise<Result>;
}

/** The figures on the screen, and what they are of. */
export interface Figures {
  readonly dataset: string;
  readonly definition: Report;
  readonly checked: Checked;
  readonly result: Result;
  /** How long the run took, by this page's clock. */
  readonly tookMs: number;
}

export interface RunState {
  /** The last answer of a check, and the definition it is about. */
  readonly checked: Checked | null;
  readonly of: Report | null;
  readonly checking: boolean;
  readonly running: boolean;
  /** The last figures that came; they stay until new ones do. */
  readonly figures: Figures | null;
  /** The figures are of the definition and data set as they stand. */
  readonly current: boolean;
  /** Runs are slow: they wait to be asked for. */
  readonly manual: boolean;
  /** The last check or run that failed, until the next one answers. */
  readonly failure: unknown;
}

const START: RunState = {
  checked: null,
  of: null,
  checking: false,
  running: false,
  figures: null,
  current: false,
  manual: false,
  failure: null,
};

const datasetOf = (result: Result, key: string): ResultDataset | undefined =>
  result.datasets.find((dataset) => dataset.key === key);

export class Runs {
  private value: RunState = START;
  private definition: Report | null = null;
  /** The open data set; `null` while no run is wanted (the layout screen draws through the core). */
  private dataset: string | null = null;
  /** The data the last run asked about, so moving a block runs nothing. */
  private ran = '';
  private timer: unknown;
  private check: AbortController | null = null;
  private run: AbortController | null = null;

  constructor(
    private readonly port: RunPort,
    private readonly timers: RunTimers,
    private readonly changed: () => void,
  ) {}

  get state(): RunState {
    return this.value;
  }

  private set(change: Partial<RunState>): void {
    this.value = { ...this.value, ...change };
    this.changed();
  }

  /** The definition changed: it is checked in a moment, or at once when it is the first. */
  edited(definition: Report, atOnce = this.definition === null): void {
    this.definition = definition;
    this.timers.clear(this.timer);
    this.check?.abort();
    this.check = null;
    this.refresh();
    if (atOnce) void this.ask();
    else this.timer = this.timers.set(() => void this.ask(), CHECK_AFTER_MS);
  }

  /** Another data set is open; `null` when none is to be run. */
  show(dataset: string | null): void {
    if (dataset === this.dataset) return;
    this.dataset = dataset;
    this.stop();
    this.refresh();
    if (!this.value.manual) this.maybeRun();
  }

  /** The Run button. */
  runNow(): void {
    this.ran = '';
    this.maybeRun(true);
  }

  close(): void {
    this.timers.clear(this.timer);
    this.check?.abort();
    this.stop();
  }

  private part(): string {
    return this.definition === null || this.dataset === null
      ? ''
      : `${this.dataset}:${dataPart(this.definition, this.dataset)}`;
  }

  /** Whether the figures shown are still those of what is being written. */
  private refresh(): void {
    const { figures } = this.value;
    const current =
      figures !== null &&
      figures.dataset === this.dataset &&
      `${figures.dataset}:${dataPart(figures.definition, figures.dataset)}` === this.part();
    if (current !== this.value.current) this.set({ current });
  }

  private stop(): void {
    this.run?.abort();
    this.run = null;
    this.ran = '';
    if (this.value.running) this.set({ running: false });
  }

  private async ask(): Promise<void> {
    const definition = this.definition;
    if (definition === null) return;
    const control = new AbortController();
    this.check = control;
    this.set({ checking: true });
    try {
      const checked = await this.port.check(definition, control.signal);
      if (control.signal.aborted) return;
      this.check = null;
      this.set({ checked, of: definition, checking: false, failure: null });
      if (!this.value.manual) this.maybeRun();
    } catch (failure) {
      if (control.signal.aborted) return;
      this.check = null;
      this.set({ checking: false, failure });
    }
  }

  /** Runs the open data set when its definition passed the check and its figures are not here. */
  private maybeRun(asked = false): void {
    const { checked, of } = this.value;
    const { definition, dataset } = this;
    if (definition === null || dataset === null || checked === null || of !== definition || !checked.valid) return;
    const part = this.part();
    if (part === this.ran || (this.value.current && !asked)) return;
    this.run?.abort();
    void this.start(definition, dataset, checked, part);
  }

  private async start(definition: Report, dataset: string, checked: Checked, part: string): Promise<void> {
    const control = new AbortController();
    this.run = control;
    this.ran = part;
    this.set({ running: true });
    const began = this.timers.now();
    const slow = this.timers.set(() => this.set({ manual: true }), SLOW_MS);
    try {
      const result = await this.port.preview(definition, dataset, control.signal);
      if (control.signal.aborted) return;
      const timedOut = datasetOf(result, dataset)?.status === 'timedOut';
      const manual = timedOut || this.timers.now() - began > SLOW_MS;
      this.run = null;
      this.set({
        running: false,
        manual,
        failure: null,
        figures: { dataset, definition, checked, result, tookMs: this.timers.now() - began },
        current: true,
      });
      this.refresh();
    } catch (failure) {
      if (control.signal.aborted) return;
      this.run = null;
      this.ran = '';
      this.set({ running: false, failure });
    } finally {
      this.timers.clear(slow);
    }
  }
}
