// One item edited as a whole (kn-dev spec p8/45 R1–R9): what was loaded and its ETag, what is being
// written, its undo steps, the draft the tab keeps, and a save that never loses either person's work.
// An editor says how the item is read, what a save sends and how it is sent; nothing here knows what
// the item is. No DOM, no React.
import { ApiError } from '@kn/sdk';
import type { DraftStorage } from '../context.tsx';
import { commit, type EditHistory, redo, startHistory, undo } from './history.ts';

/** JSON with its members in order, so two equal values compare equal however they were written. */
export function canonical(value: unknown): string {
  if (Array.isArray(value)) return `[${value.map(canonical).join(',')}]`;
  if (typeof value === 'object' && value !== null) {
    return `{${Object.entries(value)
      .filter(([, one]) => one !== undefined)
      .sort(([left], [right]) => (left < right ? -1 : 1))
      .map(([name, one]) => `${JSON.stringify(name)}:${canonical(one)}`)
      .join(',')}}`;
  }
  return JSON.stringify(value) ?? 'null';
}

/** Whether two values say the same. Plain values are never serialized: one may be megabytes of text. */
export const same = (left: unknown, right: unknown): boolean =>
  left === right ||
  (typeof left === 'object' && typeof right === 'object' && canonical(left) === canonical(right)) ||
  (left ?? null) === (right ?? null);

/** The members of `now` that differ from `base`, a removed one as null; null when none does. */
export function changedMembers<T extends object>(now: T, base: T, ignored: readonly string[] = []): Partial<T> | null {
  const [left, right] = [now as Record<string, unknown>, base as Record<string, unknown>];
  const names = [...new Set([...Object.keys(left), ...Object.keys(right)])].filter(
    (name) => !ignored.includes(name) && !same(left[name], right[name]),
  );
  return names.length === 0
    ? null
    : (Object.fromEntries(names.map((name) => [name, left[name] ?? null])) as Partial<T>);
}

export interface Loaded<T> {
  readonly value: T;
  readonly etag: string | null;
}

/** What one save sends. */
export interface Saving<T> {
  /** The members this person changed. */
  readonly changes: Partial<T>;
  readonly value: T;
  readonly etag: string | null;
  /** What goes with this save and is no edit: a publish, a copy's name. */
  readonly extra?: unknown;
}

export interface Saved<T> extends Loaded<T> {
  /** The item's draft key from now on, when this save made a new item. */
  readonly key?: string;
}

export interface SessionPort<T extends object> {
  load(): Promise<Loaded<T>>;
  save(saving: Saving<T>): Promise<Saved<T>>;
  /** What a save sends; `changedMembers` unless the editor's value holds more than the item. */
  changed?(now: T, base: T): Partial<T> | null;
  /** Changes over another value; its members one by one unless the editor says otherwise. */
  merge?(onto: T, changes: Partial<T>): T;
}

export interface SessionDeps<T extends object> {
  readonly port: SessionPort<T>;
  /** The tab's drafts (`BlocksEditing.drafts`); null where the host keeps none. */
  readonly storage: DraftStorage | null;
  now(): number;
}

/** What the tab keeps of an unsaved change: the changed members only, since an item may be large. */
export interface KeptDraft<T> {
  readonly changes: Partial<T>;
  readonly etag: string | null;
}

export interface SessionState<T> {
  /** What the server has, as far as this tab knows; null for an item not saved yet. */
  readonly base: T | null;
  readonly etag: string | null;
  readonly history: EditHistory<T>;
  readonly saving: boolean;
  readonly savedAt: number | null;
  /** The last save was refused, with what it sent; gone with the next save. */
  readonly refusal: { readonly error: unknown; readonly sent: T } | null;
  /** Somebody saved another version meanwhile: what the server has now. */
  readonly conflict: { readonly theirs: Loaded<T>; readonly extra?: unknown } | null;
  /** A draft this tab kept from before, offered once; `older` when the item has changed since. */
  readonly offered: (KeptDraft<T> & { readonly older: boolean }) | null;
  /** The tab's storage refused the draft: it is in memory only. */
  readonly unkept: boolean;
}

export type Outcome = 'saved' | 'nothing' | 'refused' | 'conflict';

/** A port's own word that another version was saved, when it finds out before it writes. */
export class StaleWrite extends Error {}

export const isStaleWrite = (error: unknown): boolean =>
  error instanceof StaleWrite || (error instanceof ApiError && (error.code === 'STALE_WRITE' || error.status === 412));

/** How often a save is sent again over changes that are none of the editor's (R6). */
const SILENT_RETRIES = 3;

export const draftKey = (editor: string, item: string, user: string): string => `${editor}:${item}:${user}`;

const isPlain = (value: unknown): value is Record<string, unknown> =>
  typeof value === 'object' && value !== null && !Array.isArray(value);

/** What a tab kept under a key; anything that is no draft is none. */
export function readDraft<T>(storage: DraftStorage | null, key: string): KeptDraft<T> | null {
  try {
    const draft: unknown = JSON.parse(storage?.getItem(key) ?? 'null');
    return isPlain(draft) && isPlain(draft.changes)
      ? { changes: draft.changes as Partial<T>, etag: typeof draft.etag === 'string' ? draft.etag : null }
      : null;
  } catch {
    return null;
  }
}

/** Whether a kept member could stand in the value: the shape the value has there, or nothing. */
const alike = (kept: unknown, now: unknown): boolean =>
  kept === null ||
  now === null ||
  now === undefined ||
  (typeof kept === typeof now && Array.isArray(kept) === Array.isArray(now));

export class EditSession<T extends object> {
  private value: SessionState<T>;
  private key: string | null = null;
  private readonly listeners = new Set<() => void>();

  constructor(
    private readonly deps: SessionDeps<T>,
    start: Loaded<T>,
    options: { readonly key?: string; readonly isNew?: boolean } = {},
  ) {
    this.value = EditSession.opened(start, options.isNew === true);
    this.offer(options.key ?? null);
  }

  private static opened<T>(start: Loaded<T>, isNew: boolean): SessionState<T> {
    return {
      base: isNew ? null : start.value,
      etag: start.etag,
      history: startHistory(start.value),
      saving: false,
      savedAt: null,
      refusal: null,
      conflict: null,
      offered: null,
      unkept: false,
    };
  }

  get state(): SessionState<T> {
    return this.value;
  }

  readonly subscribe = (listener: () => void): (() => void) => {
    this.listeners.add(listener);
    return () => this.listeners.delete(listener);
  };

  private set(change: Partial<SessionState<T>>): void {
    this.value = { ...this.value, ...change };
    for (const listener of this.listeners) listener();
  }

  /** What is being written. */
  get present(): T {
    return this.value.history.present;
  }

  get dirty(): boolean {
    return this.value.base === null || this.changes() !== null;
  }

  /** Leaving would lose something: an item just begun has nothing of this person's in it yet. */
  get atRisk(): boolean {
    return this.dirty && (this.value.base !== null || this.canUndo);
  }

  get canUndo(): boolean {
    return this.value.history.past.length > 0;
  }

  get canRedo(): boolean {
    return this.value.history.future.length > 0;
  }

  private changed(now: T, from: T): Partial<T> | null {
    const { changed } = this.deps.port;
    return changed === undefined ? changedMembers(now, from) : changed(now, from);
  }

  private merge(onto: T, changes: Partial<T>): T {
    const { merge } = this.deps.port;
    return merge === undefined ? { ...onto, ...changes } : merge(onto, changes);
  }

  /** What a save would send; everything of an item not saved yet. */
  private changes(): Partial<T> | null {
    const { base } = this.value;
    return base === null ? this.present : this.changed(this.present, base);
  }

  // ---- editing ----

  /** One edit. `whole` (a thing added, moved, copied or removed) is always a step of its own. */
  edit(next: T | ((now: T) => T), whole = false): void {
    const value = typeof next === 'function' ? next(this.present) : next;
    if (value === this.present) return;
    this.move(commit(this.value.history, value, this.deps.now(), whole));
  }

  /** Changes what is written as part of the step before it: what the editor itself adds to an edit. */
  amend(next: (now: T) => T): void {
    this.move({ ...this.value.history, present: next(this.present) });
  }

  undo(): void {
    this.move(undo(this.value.history));
  }

  redo(): void {
    this.move(redo(this.value.history));
  }

  private move(history: EditHistory<T>): void {
    if (history === this.value.history) return;
    this.set({ history });
    this.keep();
  }

  // ---- the draft (R3) ----

  private offer(key: string | null): void {
    this.key = key;
    const draft = this.kept();
    if (draft === null) return;
    const { base, etag } = this.value;
    if (this.changed(this.merge(this.present, draft.changes), this.present) === null) {
      // It says what the item says. Of an item never saved it is the only copy.
      if (base !== null) this.drop();
    } else this.value = { ...this.value, offered: { ...draft, older: base !== null && draft.etag !== etag } };
  }

  /** The draft the tab kept under the key; anything else there is none. */
  private kept(): KeptDraft<T> | null {
    const draft = this.key === null ? null : readDraft<T>(this.deps.storage, this.key);
    const now = this.present as Record<string, unknown>;
    return draft !== null && Object.entries(draft.changes).every(([name, one]) => alike(one, now[name])) ? draft : null;
  }

  private drop(): void {
    try {
      if (this.key !== null) this.deps.storage?.removeItem(this.key);
    } catch {
      // Nothing to drop.
    }
  }

  private keep(): void {
    const { storage } = this.deps;
    // A draft still offered is not written over before the person has answered.
    if (storage === null || this.key === null || this.value.offered !== null) return;
    const changes = this.changes();
    let unkept = false;
    if (changes === null) this.drop();
    else {
      try {
        storage.setItem(this.key, JSON.stringify({ changes, etag: this.value.etag } satisfies KeptDraft<T>));
      } catch {
        // Full or off. What it kept before is older than what is written: it must not be offered.
        this.drop();
        unkept = true;
      }
    }
    if (unkept !== this.value.unkept) this.set({ unkept });
  }

  /** Takes the offered draft up, as one step that can be undone. */
  restore(): void {
    const { offered } = this.value;
    if (offered === null) return;
    this.set({ offered: null });
    this.edit((now) => this.merge(now, offered.changes), true);
  }

  /** Leaves the offered draft behind. */
  discardDraft(): void {
    if (this.value.offered === null) return;
    this.set({ offered: null });
    this.keep();
  }

  /** The person left the page and its changes behind: nothing of them is offered later. */
  abandon(): void {
    this.drop();
    this.key = null;
  }

  /** Goes back to what the server has, as one step that can be undone. */
  discard(): void {
    const { base } = this.value;
    if (base === null) return;
    this.set({ refusal: null });
    if (this.dirty) this.edit(base, true);
  }

  // ---- saving (R6–R9) ----

  async save(extra?: unknown): Promise<Outcome> {
    if (this.value.saving || (this.changes() === null && extra === undefined)) return 'nothing';
    this.set({ saving: true, refusal: null });
    for (let tries = 0; ; tries += 1) {
      const { etag } = this.value;
      const sent = this.present;
      const changes = this.changes();
      if (changes === null && extra === undefined) {
        // All of it was undone while the item was read again.
        this.set({ saving: false });
        return 'nothing';
      }
      try {
        this.stored(sent, await this.deps.port.save({ changes: changes ?? {}, value: sent, etag, extra }));
        return 'saved';
      } catch (error) {
        if (!isStaleWrite(error)) return this.refused(error, sent);
      }
      let theirs: Loaded<T>;
      try {
        theirs = await this.deps.port.load();
      } catch (error) {
        return this.refused(error, sent);
      }
      const { base } = this.value;
      // Only something this editor does not show changed: a share, a folder, a use count (R6).
      const silent = base !== null && theirs.etag !== etag && this.changed(theirs.value, base) === null;
      if (!silent || tries === SILENT_RETRIES) {
        this.set({ saving: false, conflict: { theirs, extra } });
        return 'conflict';
      }
      this.set({ etag: theirs.etag });
    }
  }

  private refused(error: unknown, sent: T): Outcome {
    this.set({ saving: false, refusal: { error, sent } });
    return 'refused';
  }

  private stored(sent: T, saved: Saved<T>): void {
    // What was typed while it was saved stays, and is not saved yet (R9).
    const since = this.changed(this.present, sent);
    const present = since === null ? saved.value : this.merge(saved.value, since);
    this.set({
      base: saved.value,
      etag: saved.etag,
      history: { ...this.value.history, present, at: Number.NEGATIVE_INFINITY },
      saving: false,
      savedAt: this.deps.now(),
      conflict: null,
    });
    if (saved.key !== undefined && saved.key !== this.key) {
      this.drop();
      this.key = saved.key;
    }
    this.keep();
  }

  /** Part of what is being saved is on the server already, whatever comes of the rest. */
  settle(part: Partial<T>): void {
    const { base } = this.value;
    if (base === null) return;
    this.set({ base: this.merge(base, part) });
    this.keep();
  }

  /**
   * The server has another version: each step keeps only what this person changed in it, so neither
   * a save nor an undo puts back what somebody else replaced.
   */
  private rebased(theirs: Loaded<T>): void {
    const { base, history } = this.value;
    const over = (step: T): T => {
      const changes = base === null ? null : this.changed(step, base);
      return changes === null ? theirs.value : this.merge(theirs.value, changes);
    };
    this.set({
      base: theirs.value,
      etag: theirs.etag,
      refusal: null,
      conflict: null,
      history: {
        present: over(history.present),
        past: history.past.map(over),
        future: history.future.map(over),
        at: Number.NEGATIVE_INFINITY,
      },
    });
  }

  /** Something beside this session wrote the item: its edits stay, over the new version. */
  adopt(written: Loaded<T>): void {
    this.rebased(written);
    this.keep();
  }

  /** Puts the server's version in, as one step: this person's own work is one undo away. */
  take(theirs: Loaded<T>): void {
    this.rebased(theirs);
    if (this.changes() === null) this.keep();
    else this.edit(theirs.value, true);
  }

  /** Reads the item again and puts it in: after a revert. */
  async reload(): Promise<void> {
    try {
      this.take(await this.deps.port.load());
    } catch (error) {
      this.refused(error, this.present);
    }
  }

  /** R7: the other version. */
  takeTheirs(): void {
    const { conflict } = this.value;
    if (conflict !== null) this.take(conflict.theirs);
  }

  /** R7: this person's changes over the other version; what else the other changed stays. */
  async saveMine(): Promise<Outcome> {
    const { conflict } = this.value;
    if (conflict === null) return 'nothing';
    this.adopt(conflict.theirs);
    return this.save(conflict.extra);
  }

  /** R7: neither yet. */
  keepEditing(): void {
    this.set({ conflict: null });
  }
}
