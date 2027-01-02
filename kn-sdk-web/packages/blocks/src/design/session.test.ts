import { ApiError } from '@kn/sdk';
import { describe, expect, it } from 'vitest';
import type { DraftStorage } from '../context.tsx';
import { COALESCE_MS, UNDO_DEPTH } from './history.ts';
import {
  canonical,
  changedMembers,
  draftKey,
  EditSession,
  type Loaded,
  type Saving,
  type SessionPort,
  StaleWrite,
} from './session.ts';

interface Item {
  readonly title: string;
  readonly note: string | null;
  readonly body: readonly string[];
}

const ITEM: Item = { title: 'One', note: null, body: ['a'] };
const KEY = draftKey('item', 'i1', 'u1');
const stale = () =>
  new ApiError({ kind: 'http', status: 409, errors: [{ status: '409', code: 'STALE_WRITE', title: 'Conflict' }] });
const invalid = () => new ApiError({ kind: 'http', status: 422, errors: [{ status: '422', code: 'X', title: 'No' }] });

function storage(full = false) {
  const kept = new Map<string, string>();
  const port: DraftStorage & { kept: Map<string, string>; full: boolean } = {
    kept,
    full,
    getItem: (key) => kept.get(key) ?? null,
    setItem: (key, value) => {
      if (port.full) throw new Error('full');
      kept.set(key, value);
    },
    removeItem: (key) => void kept.delete(key),
  };
  return port;
}

/** A server with one item, whose writes need its current ETag. */
function server(start: Item = ITEM) {
  const row = { value: start, version: 1 };
  const sent: Saving<Item>[] = [];
  const loaded = (): Loaded<Item> => ({ value: row.value, etag: `"${row.version}"` });
  const port: SessionPort<Item> = {
    load: async () => loaded(),
    save: async (saving) => {
      sent.push(saving);
      if (saving.etag !== `"${row.version}"`) throw stale();
      row.value = { ...row.value, ...saving.changes };
      row.version += 1;
      return loaded();
    },
  };
  /** Somebody else's write; a share changes the version and nothing the editor shows. */
  const other = (change: Partial<Item>) => {
    row.value = { ...row.value, ...change };
    row.version += 1;
  };
  return { port, row, sent, other, loaded };
}

function open(options: { port?: Partial<SessionPort<Item>>; drafts?: DraftStorage; start?: Item } = {}) {
  const host = server(options.start);
  const clock = { at: 10_000 };
  const drafts = options.drafts ?? storage();
  const again = () =>
    new EditSession<Item>(
      { port: { ...host.port, ...options.port }, storage: drafts, now: () => clock.at },
      host.loaded(),
      { key: KEY },
    );
  const session = again();
  /** An edit after a pause, so it is a step of its own. */
  const later = (change: Partial<Item>) => {
    clock.at += COALESCE_MS;
    session.edit((now) => ({ ...now, ...change }));
  };
  return { ...host, session, clock, drafts, again, later };
}

describe('undo (R2)', () => {
  it('joins what is typed within the window, and never a thing added', () => {
    const { session, clock } = open();
    session.edit((now) => ({ ...now, title: 'O' }));
    clock.at += COALESCE_MS - 1;
    session.edit((now) => ({ ...now, title: 'On' }));
    session.edit((now) => ({ ...now, body: ['a', 'b'] }), true);
    session.edit((now) => ({ ...now, title: 'Onc' }));
    expect(session.present).toEqual({ title: 'Onc', note: null, body: ['a', 'b'] });
    session.undo();
    expect(session.present).toEqual({ title: 'On', note: null, body: ['a', 'b'] });
    session.undo();
    expect(session.present).toEqual({ title: 'On', note: null, body: ['a'] });
    session.undo();
    expect(session.present).toEqual(ITEM);
    expect([session.canUndo, session.dirty]).toEqual([false, false]);
    session.redo();
    session.redo();
    session.redo();
    expect(session.present.title).toBe('Onc');
    expect(session.canRedo).toBe(false);
  });

  it('keeps a hundred steps', () => {
    const { session, later } = open();
    expect(UNDO_DEPTH).toBe(100);
    for (let n = 0; n < 130; n += 1) later({ title: `t${n}` });
    for (let n = 0; n < 130; n += 1) session.undo();
    expect(session.present.title).toBe('t29');
  });

  it('what the editor adds to an edit is part of its step', () => {
    const { session, later } = open();
    later({ title: 'Two' });
    session.amend((now) => ({ ...now, body: ['a', 'z'] }));
    session.undo();
    expect(session.present).toEqual(ITEM);
  });
});

describe('drafts (R3)', () => {
  it('keeps the changed members only, and drops them when nothing differs', () => {
    const { session, drafts, later } = open();
    later({ title: 'Two' });
    expect(JSON.parse(drafts.getItem(KEY) ?? '')).toEqual({ changes: { title: 'Two' }, etag: '"1"' });
    session.undo();
    expect(drafts.getItem(KEY)).toBeNull();
  });

  it('is offered on reopening: restored as one step, or discarded', () => {
    const { later, again, drafts } = open();
    later({ title: 'Two' });
    const taken = again();
    expect(taken.state.offered).toEqual({ changes: { title: 'Two' }, etag: '"1"', older: false });
    expect(taken.present).toEqual(ITEM);
    taken.restore();
    expect(taken.present.title).toBe('Two');
    expect(taken.dirty).toBe(true);
    taken.undo();
    expect(taken.present).toEqual(ITEM);
    taken.redo();
    const left = again();
    left.discardDraft();
    expect(left.state.offered).toBeNull();
    expect(drafts.getItem(KEY)).toBeNull();
    expect(again().state.offered).toBeNull();
  });

  it('says that the item changed since, and restores over what it is now', () => {
    const { later, again, other } = open();
    later({ title: 'Two' });
    other({ note: 'theirs' });
    const session = again();
    expect(session.state.offered?.older).toBe(true);
    session.restore();
    expect(session.present).toEqual({ title: 'Two', note: 'theirs', body: ['a'] });
  });

  it('is not written over while it is offered', () => {
    const { later, again, drafts } = open();
    later({ title: 'Two' });
    const session = again();
    session.edit((now) => ({ ...now, note: 'x' }));
    expect(JSON.parse(drafts.getItem(KEY) ?? '').changes).toEqual({ title: 'Two' });
    session.discardDraft();
    expect(JSON.parse(drafts.getItem(KEY) ?? '').changes).toEqual({ note: 'x' });
  });

  it.each([
    ['no JSON', '{'],
    ['another shape', '{"written":{"title":"x"}}'],
    ['a member of another kind', '{"changes":{"body":"x"},"etag":null}'],
    ['a list for the members', '{"changes":["x"],"etag":null}'],
  ])('one that does not parse is none: %s', (_, kept) => {
    const drafts = storage();
    drafts.kept.set(KEY, kept);
    expect(open({ drafts }).session.state.offered).toBeNull();
  });

  it('is dropped by a save', async () => {
    const { session, drafts, later } = open();
    later({ title: 'Two' });
    await session.save();
    expect(drafts.getItem(KEY)).toBeNull();
  });

  it('is dropped when the page is left and its changes discarded', () => {
    const { session, drafts, later } = open();
    later({ title: 'Two' });
    session.abandon();
    expect(drafts.getItem(KEY)).toBeNull();
  });

  it('stays in memory when the storage refuses it, and says so', () => {
    const drafts = storage();
    const { session, later } = open({ drafts });
    later({ title: 'Two' });
    drafts.full = true;
    later({ title: 'Three' });
    expect(session.state.unkept).toBe(true);
    expect(session.present.title).toBe('Three');
    // The older draft is gone: it would be offered in place of what is written.
    expect(drafts.getItem(KEY)).toBeNull();
    drafts.full = false;
    later({ title: 'Four' });
    expect(session.state.unkept).toBe(false);
  });
});

describe('saving', () => {
  it('sends the changed members under the ETag, and nothing when nothing changed', async () => {
    const { session, sent, later } = open();
    expect(await session.save()).toBe('nothing');
    later({ title: 'Two' });
    expect(await session.save()).toBe('saved');
    expect(sent).toMatchObject([{ changes: { title: 'Two' }, etag: '"1"' }]);
    expect(session.state).toMatchObject({ etag: '"2"', saving: false });
    expect(session.dirty).toBe(false);
    session.undo();
    expect(session.present).toEqual(ITEM);
    expect(session.dirty).toBe(true);
  });

  it('keeps what was typed while the request ran (R9)', async () => {
    const { session, row, later } = open();
    later({ title: 'Two', note: 'n' });
    const saving = session.save();
    later({ title: 'Three' });
    expect(session.state.saving).toBe(true);
    await saving;
    expect(row.value.title).toBe('Two');
    expect(session.present).toEqual({ title: 'Three', note: 'n', body: ['a'] });
    expect(session.dirty).toBe(true);
  });

  it('takes what the server made of it where nothing was typed since', async () => {
    const port = { save: async () => ({ value: { ...ITEM, title: 'Two.' }, etag: '"2"' }) };
    const { session, later } = open({ port });
    later({ title: 'Two' });
    await session.save();
    expect(session.present.title).toBe('Two.');
    expect(session.dirty).toBe(false);
  });

  it('a refusal keeps the edit, with what was sent, until the next save (R9)', async () => {
    const error = invalid();
    const answers = [
      () => Promise.reject(error),
      () => Promise.resolve({ value: { ...ITEM, title: 'Two' }, etag: '"2"' }),
    ];
    const port = { save: async () => (answers.shift() as () => Promise<Loaded<Item>>)() };
    const { session, later, drafts } = open({ port });
    later({ title: 'Two' });
    expect(await session.save()).toBe('refused');
    expect(session.state.refusal).toEqual({ error, sent: { ...ITEM, title: 'Two' } });
    expect(session.dirty).toBe(true);
    expect(drafts.getItem(KEY)).not.toBeNull();
    await session.save();
    expect(session.state.refusal).toBeNull();
  });

  it('what a refusal said goes with the changes it was about', async () => {
    const { session, later } = open({ port: { save: () => Promise.reject(invalid()) } });
    later({ title: 'Two' });
    await session.save();
    session.discard();
    expect(session.state.refusal).toBeNull();
  });

  it('a save over a change this editor does not show is sent again in silence (R6)', async () => {
    const { session, sent, other, later } = open();
    later({ title: 'Two' });
    other({});
    expect(await session.save()).toBe('saved');
    expect(sent.map(({ etag }) => etag)).toEqual(['"1"', '"2"']);
    expect(session.state.conflict).toBeNull();
  });

  it('asks in the end when the item never stands still', async () => {
    let version = 1;
    const port = {
      load: async () => {
        version += 1;
        return { value: ITEM, etag: `"${version}"` };
      },
      save: async () => Promise.reject(stale()),
    };
    const { session, later } = open({ port });
    later({ title: 'Two' });
    expect(await session.save()).toBe('conflict');
  });
});

describe('a conflict (R7)', () => {
  it("their version is one step, and the person's own work one undo away", async () => {
    const { session, other, later } = open();
    later({ title: 'Mine' });
    other({ title: 'Theirs', note: 'n' });
    expect(await session.save()).toBe('conflict');
    expect(session.present.title).toBe('Mine');
    session.takeTheirs();
    expect(session.present).toEqual({ title: 'Theirs', note: 'n', body: ['a'] });
    expect([session.dirty, session.state.conflict]).toEqual([false, null]);
    session.undo();
    // What the other person changed beside it stays: saving this takes nothing of theirs back.
    expect(session.present).toEqual({ title: 'Mine', note: 'n', body: ['a'] });
  });

  it('mine sends only what this person changed, under the version just read', async () => {
    const { session, row, sent, other, later } = open();
    later({ title: 'Mine' });
    other({ body: ['theirs'] });
    await session.save();
    expect(await session.saveMine()).toBe('saved');
    expect(sent.at(-1)).toMatchObject({ changes: { title: 'Mine' }, etag: '"2"' });
    expect(row.value).toEqual({ title: 'Mine', note: null, body: ['theirs'] });
    session.undo();
    await session.save();
    expect(row.value).toEqual({ title: 'One', note: null, body: ['theirs'] });
  });

  it('a further conflict asks again', async () => {
    const { session, row, other, later } = open();
    later({ title: 'Mine' });
    other({ note: 'first' });
    await session.save();
    other({ note: 'second' });
    expect(await session.saveMine()).toBe('conflict');
    expect(await session.saveMine()).toBe('saved');
    expect(row.value).toMatchObject({ title: 'Mine', note: 'second' });
  });

  it('keeping on editing answers nothing: the next save asks again', async () => {
    const { session, other, later } = open();
    later({ title: 'Mine' });
    other({ note: 'n' });
    await session.save();
    session.keepEditing();
    expect(session.state.conflict).toBeNull();
    expect(await session.save()).toBe('conflict');
  });
});

describe('a save of more than one thing (R8a)', () => {
  it('a port that finds another version before it writes is a conflict too', async () => {
    const { session, later } = open({
      port: {
        load: async () => ({ value: { ...ITEM, note: 'theirs' }, etag: '"9"' }),
        save: () => Promise.reject(new StaleWrite()),
      },
    });
    later({ title: 'Mine' });
    expect(await session.save()).toBe('conflict');
  });

  it('what is on the server already is no change any more, whatever became of the rest', async () => {
    const at: { session?: EditSession<Item> } = {};
    const opened = open({
      port: {
        save: () => {
          at.session?.settle({ note: 'written' });
          return Promise.reject(invalid());
        },
      },
    });
    at.session = opened.session;
    opened.later({ title: 'Two', note: 'written' });
    await opened.session.save();
    expect(JSON.parse(opened.drafts.getItem(KEY) ?? '').changes).toEqual({ title: 'Two' });
  });

  it('what goes with a save and is no edit is sent, and sent again after a conflict', async () => {
    const { session, sent, other } = open();
    other({ note: 'theirs' });
    expect(await session.save({ published: true })).toBe('conflict');
    expect(await session.saveMine()).toBe('saved');
    expect(sent.map(({ extra }) => extra)).toEqual([{ published: true }, { published: true }]);
  });
});

describe('an item not saved yet', () => {
  const begin = (drafts: DraftStorage, save: SessionPort<Item>['save'], start = ITEM) =>
    new EditSession<Item>(
      { port: { load: () => Promise.reject(new Error('none')), save }, storage: drafts, now: () => 0 },
      { value: start, etag: null },
      { key: 'item:new:u1', isNew: true },
    );

  it('is unsaved from the start, at risk once edited, and gets its key with the first save', async () => {
    const drafts = storage();
    const session = begin(drafts, async ({ value }) => ({ value, etag: '"1"', key: KEY }));
    expect([session.dirty, session.atRisk]).toEqual([true, false]);
    session.edit({ ...ITEM, title: 'Two' });
    expect(session.atRisk).toBe(true);
    expect(JSON.parse(drafts.getItem('item:new:u1') ?? '').changes).toEqual({ ...ITEM, title: 'Two' });
    expect(await session.save()).toBe('saved');
    expect(drafts.kept.size).toBe(0);
    expect(session.dirty).toBe(false);
    session.edit({ ...ITEM, title: 'Three' });
    expect([...drafts.kept.keys()]).toEqual([KEY]);
  });
});

describe('a write beside the session', () => {
  it('keeps the edits over it, and puts a reverted version in as a step', async () => {
    const { session, other, later, loaded } = open();
    later({ title: 'Mine' });
    other({ note: 'n' });
    session.adopt(loaded());
    expect(session.present).toEqual({ title: 'Mine', note: 'n', body: ['a'] });
    expect(session.state.etag).toBe('"2"');
    other({ title: 'Reverted' });
    await session.reload();
    expect([session.present.title, session.dirty]).toEqual(['Reverted', false]);
    session.undo();
    expect(session.present.title).toBe('Mine');
  });
});

describe('comparing', () => {
  it('ignores the order of members, and reads none as null', () => {
    expect(canonical({ b: 1, a: [{ d: 1, c: undefined }] })).toBe('{"a":[{"d":1}],"b":1}');
    expect(changedMembers({ a: { x: 1, y: 2 }, b: null }, { a: { y: 2, x: 1 } } as never)).toBeNull();
    expect(changedMembers({ a: 1 } as object, { a: 1, b: 2 } as object)).toEqual({ b: null });
  });
});
