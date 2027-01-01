// The report as it is printed (kn-dev spec p11/05 R1, R28): its paper and its page breaks, and the
// pictures of its pages, drawn by the server a moment after a change. Pure, as `run.ts` is.
import { canonical } from './draft.ts';
import type { RunTimers } from './run.ts';
import type { Report } from './types.ts';

export type PaperSetting = NonNullable<Report['paper']>;
export const PAPER_SIZES = ['A4', 'LETTER', 'A3', 'LEGAL'] as const;
export const ORIENTATIONS = ['portrait', 'landscape'] as const;

/** Changes how the report is printed; `undefined` takes a member back. */
export function setPaper(report: Report, change: { readonly [K in keyof PaperSetting]?: unknown }): Report {
  const { paper: before, ...rest } = report;
  const paper = Object.fromEntries(
    Object.entries({ ...before, ...change }).filter(
      ([, value]) => value !== undefined && !(Array.isArray(value) && value.length === 0),
    ),
  );
  if (canonical(paper) === canonical(before ?? {})) return report;
  return (Object.keys(paper).length === 0 ? rest : { ...rest, paper }) as Report;
}

export const startsPage = (report: Report | null, block: string): boolean =>
  report?.paper?.breakBefore?.includes(block) === true;

export function breakBefore(report: Report, block: string, on: boolean): Report {
  const others = (report.paper?.breakBefore ?? []).filter((id) => id !== block);
  return setPaper(report, { breakBefore: on ? [...others, block] : others });
}

/** The page breaks of the blocks there are. */
export const breaksAmong = (report: Report, ids: ReadonlySet<string>): Report =>
  report.paper?.breakBefore === undefined
    ? report
    : setPaper(report, { breakBefore: report.paper.breakBefore.filter((id) => ids.has(id)) });

/** A change is drawn this long after the last one. */
export const PAPER_AFTER_MS = 600;
/** The pages one request draws. */
export const PAGES_AT_ONCE = 3;

export interface PaperPage {
  readonly number: number;
  readonly width: number;
  readonly height: number;
  /** A `data:image/png` URL. */
  readonly image: string;
}

export interface PaperPages {
  readonly pageCount: number;
  /** A report with more has no PDF. */
  readonly maxPages: number;
  readonly pages: readonly PaperPage[];
}

export interface Printed {
  readonly title: string;
  readonly definition: Report;
}

export interface PaperPort {
  paper(what: Printed, pages: readonly number[], signal: AbortSignal): Promise<PaperPages>;
}

export interface PaperState {
  /** The last pages that came; they stay until new ones do. */
  readonly shown: PaperPages | null;
  /** The first page wanted. */
  readonly first: number;
  readonly drawing: boolean;
  /** The pages are of the report as it stands. */
  readonly current: boolean;
  readonly failure: unknown;
}

export const NO_PAPER: PaperState = { shown: null, first: 1, drawing: false, current: false, failure: null };

export class Paper {
  private value: PaperState = NO_PAPER;
  private wanted: Printed | null = null;
  private key = '';
  /** The pause is over: the pages are drawn as soon as the check says the report works. */
  private due = false;
  private valid = false;
  private timer: unknown;
  private request: AbortController | null = null;

  constructor(
    private readonly port: PaperPort,
    private readonly timers: RunTimers,
    private readonly changed: () => void,
  ) {}

  get state(): PaperState {
    return this.value;
  }

  private set(change: Partial<PaperState>): void {
    this.value = { ...this.value, ...change };
    this.changed();
  }

  /** What the open PDF tab shows, and whether the last check found it in order; `null` closes the tab. */
  want(what: Printed | null, valid: boolean): void {
    this.valid = valid;
    if (what === null) {
      this.close();
      return;
    }
    this.wanted = what;
    const key = canonical(what);
    if (key !== this.key) {
      const first = this.key === '';
      this.key = key;
      this.stop();
      this.set({ current: false, drawing: true, failure: null });
      if (first) this.due = true;
      else {
        this.timer = this.timers.set(() => {
          this.due = true;
          this.draw();
        }, PAPER_AFTER_MS);
      }
    }
    this.draw();
  }

  /** Shows the pages from `first` on. */
  turn(first: number): void {
    this.stop();
    this.due = true;
    this.set({ first, drawing: true, failure: null });
    this.draw();
  }

  /** Draws the same pages again, after a failure. */
  again(): void {
    this.turn(this.value.first);
  }

  close(): void {
    this.stop();
    this.wanted = null;
    this.key = '';
    if (this.value.drawing) this.set({ drawing: false });
  }

  private stop(): void {
    this.timers.clear(this.timer);
    this.request?.abort();
    this.request = null;
    this.due = false;
  }

  private draw(): void {
    if (!this.due || !this.valid || this.wanted === null) return;
    this.due = false;
    void this.ask(this.wanted);
  }

  private async ask(what: Printed): Promise<void> {
    const control = new AbortController();
    this.request = control;
    const { first } = this.value;
    const pages = Array.from({ length: PAGES_AT_ONCE }, (_, at) => first + at);
    try {
      const shown = await this.port.paper(what, pages, control.signal);
      if (control.signal.aborted) return;
      this.request = null;
      // The report became shorter than where the reader stood.
      if (shown.pages.length === 0 && first > 1) {
        this.turn(firstOf(shown.pageCount));
        return;
      }
      this.set({ shown, drawing: false, current: true, failure: null });
    } catch (failure) {
      if (control.signal.aborted) return;
      this.request = null;
      this.set({ drawing: false, failure });
    }
  }
}

/** The first page of the group that holds `page`. */
export const firstOf = (page: number): number =>
  Math.floor((Math.max(page, 1) - 1) / PAGES_AT_ONCE) * PAGES_AT_ONCE + 1;
