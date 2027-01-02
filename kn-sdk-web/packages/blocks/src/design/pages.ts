// Pictures of pages the server draws of what is being edited (kn-dev spec p8/45 R23): a moment after
// the last change, one request at a time, the last pictures staying until the next come. Pure.
import { canonical } from './session.ts';

/** A change is drawn this long after the last one. */
export const PAGES_AFTER_MS = 600;

export interface PagePicture {
  readonly number: number;
  readonly width: number;
  readonly height: number;
  /** A `data:image/png` URI; anything else is not shown. */
  readonly image: string;
}

export interface Pictures {
  readonly pageCount: number;
  readonly pages: readonly PagePicture[];
}

export interface PageTimers {
  set(run: () => void, ms: number): unknown;
  clear(handle: unknown): void;
}

export interface PicturesState<A extends Pictures = Pictures> {
  /** The last answer that came; it stays until there is a new one. */
  readonly shown: A | null;
  /** The first page wanted, counted among the pages there are to turn. */
  readonly first: number;
  readonly drawing: boolean;
  /** The pictures are of the thing as it stands. */
  readonly current: boolean;
  readonly failure: unknown;
}

export interface PicturesOptions<W, A extends Pictures> {
  readonly draw: (what: W, pages: readonly number[], signal: AbortSignal) => Promise<A>;
  readonly timers: PageTimers;
  readonly changed: () => void;
  /** The pages one request draws. */
  readonly atOnce: number;
  /**
   * `pause` draws after each pause, `open` also at once when it is opened, and `asked` only on
   * `again`, for a request too big to send by itself.
   */
  readonly when?: 'open' | 'pause' | 'asked';
}

export const NO_PICTURES: PicturesState<never> = {
  shown: null,
  first: 1,
  drawing: false,
  current: false,
  failure: null,
};

/** The first page of the group of `atOnce` that holds `page`. */
export const firstOf = (page: number, atOnce: number): number =>
  Math.floor((Math.max(page, 1) - 1) / atOnce) * atOnce + 1;

const PNG_URI = /^data:image\/png;base64,[A-Za-z0-9+/]+={0,2}$/;

/** A picture as the renderer sends it: a PNG data URI, else nothing, never another address. */
export const pngUri = (image: string): string | undefined => (PNG_URI.test(image) ? image : undefined);

export class PagePictures<W, A extends Pictures = Pictures> {
  private value: PicturesState<A> = NO_PICTURES;
  private wanted: W | null = null;
  /** The pages to turn through; all of them by default. */
  private numbers: readonly number[] | null = null;
  private key = '';
  /** The pause is over: the pages are drawn as soon as the thing is ready. */
  private due = false;
  private ready = false;
  private timer: unknown;
  private request: AbortController | null = null;

  constructor(private readonly options: PicturesOptions<W, A>) {}

  get state(): PicturesState<A> {
    return this.value;
  }

  private set(change: Partial<PicturesState<A>>): void {
    this.value = { ...this.value, ...change };
    this.options.changed();
  }

  /** What is to be drawn, and whether it can be yet; `null` when nothing is. */
  want(what: W | null, ready = true, numbers: readonly number[] | null = null): void {
    this.ready = ready;
    this.numbers = numbers;
    if (what === null) {
      this.close();
      return;
    }
    this.wanted = what;
    const key = canonical(what);
    if (key !== this.key) {
      const opened = this.key === '';
      this.key = key;
      if (this.options.when === 'asked') {
        if (this.value.current) this.set({ current: false });
        return;
      }
      this.stop();
      this.set({ current: false, drawing: true, failure: null });
      if (opened && this.options.when === 'open') this.due = true;
      else {
        this.timer = this.options.timers.set(() => {
          this.due = true;
          this.draw();
        }, PAGES_AFTER_MS);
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

  /** Draws the same pages again: after a failure, or because they were asked for. */
  again(): void {
    const most = this.numbers?.length ?? Number.POSITIVE_INFINITY;
    this.turn(this.value.first <= most ? this.value.first : firstOf(most, this.options.atOnce));
  }

  close(): void {
    this.stop();
    this.wanted = null;
    this.key = '';
    if (this.value.drawing) this.set({ drawing: false });
  }

  private stop(): void {
    this.options.timers.clear(this.timer);
    this.request?.abort();
    this.request = null;
    this.due = false;
  }

  private draw(): void {
    if (!this.due || !this.ready || this.wanted === null) return;
    this.due = false;
    void this.ask(this.wanted, this.key);
  }

  private async ask(what: W, key: string): Promise<void> {
    const control = new AbortController();
    this.request = control;
    const { first } = this.value;
    const { atOnce } = this.options;
    const pages =
      this.numbers === null
        ? Array.from({ length: atOnce }, (_, at) => first + at)
        : this.numbers.slice(first - 1, first - 1 + atOnce);
    try {
      const shown = await this.options.draw(what, pages, control.signal);
      if (control.signal.aborted) return;
      this.request = null;
      // It became shorter than where the reader stood.
      if (shown.pages.length === 0 && first > 1) {
        this.turn(firstOf(this.numbers?.length ?? shown.pageCount, atOnce));
        return;
      }
      this.set({ shown, drawing: false, current: key === this.key, failure: null });
    } catch (failure) {
      if (control.signal.aborted) return;
      this.request = null;
      this.set({ drawing: false, failure });
    }
  }
}
