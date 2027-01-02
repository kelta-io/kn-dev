// The view builder's own part of a save (kn-dev spec p8/45 R8a): the page's words are rows of their
// own, written before the view and never for a view somebody else has changed.

import { type ApiClient, ApiError, type ViewDefinition } from '@kn/sdk';
import { describe, expect, it } from 'vitest';
import { BuilderStore } from './store.ts';

const TITLE = 'shell.setup.title';
const INTRO = 'shell.setup.intro';

const DEFINITION = {
  schemaVersion: 1,
  state: {},
  sources: {},
  actions: {},
  nodes: [
    {
      kind: 'component',
      id: 'heading',
      type: 'kn.header',
      componentVersion: '1.0.0',
      props: { title: { $message: TITLE } },
      slots: {},
      events: {},
    },
  ],
} as unknown as ViewDefinition;

class Drafts {
  readonly items = new Map<string, string>();
  getItem = (key: string) => this.items.get(key) ?? null;
  setItem = (key: string, value: string) => void this.items.set(key, value);
  removeItem = (key: string) => void this.items.delete(key);
}

/** A server with one view and two words, each written under its own id. */
class Server {
  readonly writes: string[] = [];
  version = 1;
  view: Record<string, unknown> = {
    name: 'core.setup',
    displayName: 'Setup',
    description: null,
    area: 'setup',
    published: true,
    definition: DEFINITION,
  };
  words: Record<string, string> = { [TITLE]: 'Setup', [INTRO]: 'Welcome' };
  /** Runs when a word is written. */
  onWord: (key: string) => void = () => undefined;

  /** What somebody else saves. */
  elsewhere(change: Record<string, unknown>): void {
    this.view = { ...this.view, ...change };
    this.version += 1;
  }

  private reply() {
    return { data: { data: { id: 'v1', attributes: this.view } }, etag: `"${this.version}"` };
  }

  readonly api = {
    get: async (path: string, read?: { query?: Record<string, string> | readonly [string, string][] }) => {
      const query = new URLSearchParams((read?.query ?? {}) as Record<string, string>);
      if (path === '/api/components') return { data: { data: [] }, etag: null };
      if (path === '/api/ui/messages') {
        return { data: { data: { id: 'en', attributes: { messages: { ...this.words } } } }, etag: null };
      }
      if (path === '/api/ui-messages') {
        const key = query.get('filter[key][eq]') ?? '';
        return {
          data: { data: [{ type: 'ui-messages', id: key, attributes: { text: this.words[key] } }] },
          etag: null,
        };
      }
      return path === '/api/ui-views' ? { data: { data: [this.reply().data.data] }, etag: null } : this.reply();
    },
    post: () => new Promise(() => undefined),
    patch: async (
      path: string,
      body: { data: { id: string; attributes: Record<string, unknown> } },
      how?: { ifMatch?: string },
    ) => {
      const { id, attributes } = body.data;
      if (path.startsWith('/api/ui-messages/')) {
        this.onWord(id);
        this.words[id] = String(attributes.text);
        this.writes.push(`word ${id}`);
        return { data: { data: { id, attributes } }, etag: null };
      }
      if (how?.ifMatch !== `"${this.version}"`) {
        throw new ApiError({
          kind: 'http',
          status: 412,
          errors: [{ status: '412', code: 'STALE_WRITE', title: 'Stale' }],
        });
      }
      this.elsewhere(attributes);
      this.writes.push(`view ${Object.keys(attributes).sort().join(',')}`);
      return this.reply();
    },
  } as unknown as ApiClient;
}

async function opened(server: Server, drafts = new Drafts()): Promise<BuilderStore> {
  let now = 0;
  const timers = {
    setTimeout: () => 0,
    clearTimeout: () => undefined,
    now: () => {
      now += 1000;
      return now;
    },
  };
  const store = new BuilderStore(server.api, 'core.setup', timers, { storage: drafts, user: 'u1' });
  await store.load();
  return store;
}

const page = (store: BuilderStore, displayName: string) =>
  store.setPage({ displayName, description: null, requiredPermission: null, offeredToAgents: false });

describe('the view builder saves', () => {
  it('a stale view writes no word', async () => {
    const server = new Server();
    const store = await opened(server);
    store.setCopy(TITLE, 'Administration');
    server.elsewhere({ displayName: 'Theirs' });
    await store.save();
    expect(server.writes).toEqual([]);
    expect(store.session?.state.conflict?.theirs.value.displayName).toBe('Theirs');
    expect(store.get().wordsSaved).toBe(false);
    // Mine over theirs: the word goes, and what they changed in the view stays.
    await store.session?.saveMine();
    expect(server.writes).toEqual([`word ${TITLE}`]);
    expect(store.get().view.displayName).toBe('Theirs');
    expect(store.get().dirty).toBe(false);
  });

  it('words that change alone write no version of the view', async () => {
    const server = new Server();
    const store = await opened(server);
    store.setCopy(TITLE, 'Administration');
    await store.save();
    expect(server.writes).toEqual([`word ${TITLE}`]);
    expect(store.get().dirty).toBe(false);
  });

  it('a conflict that comes after the words says that they are saved', async () => {
    const server = new Server();
    const store = await opened(server);
    store.setCopy(TITLE, 'Administration');
    page(store, 'Mine');
    server.onWord = () => server.elsewhere({ displayName: 'Theirs' });
    await store.save();
    expect(server.writes).toEqual([`word ${TITLE}`]);
    expect(store.session?.state.conflict).not.toBeNull();
    expect(store.get().wordsSaved).toBe(true);
    // Saving again sends the view alone.
    await store.session?.saveMine();
    expect(server.writes).toEqual([`word ${TITLE}`, 'view displayName']);
  });

  it('a refused word keeps the written ones, and the view is not written', async () => {
    const server = new Server();
    const store = await opened(server);
    store.setCopy(INTRO, 'Hello');
    store.setCopy(TITLE, 'Broken');
    page(store, 'Mine');
    server.onWord = (key) => {
      if (key === TITLE) {
        throw new ApiError({
          kind: 'http',
          status: 422,
          errors: [{ status: '422', code: 'message_placeholders', detail: 'Keep the placeholders' }],
        });
      }
    };
    await store.save();
    expect(server.writes).toEqual([`word ${INTRO}`]);
    expect(store.get().copyErrors).toEqual({ [TITLE]: 'Keep the placeholders' });
    expect(store.get().refusal).toBeNull();
    server.onWord = () => undefined;
    store.setCopy(TITLE, 'Mended');
    await store.save();
    expect(server.writes).toEqual([`word ${INTRO}`, `word ${TITLE}`, 'view displayName']);
  });

  it('a change the builder does not show is no conflict, and publish is one write', async () => {
    const server = new Server();
    const store = await opened(server);
    page(store, 'Mine');
    server.elsewhere({ published: false });
    await store.save(true);
    expect(server.writes).toEqual(['view displayName,published']);
    expect(store.get().row?.published).toBe(true);
    expect(store.get().published).toBe(true);
    // Nothing else changed: unpublishing still saves.
    await store.save(false);
    expect(server.writes.at(-1)).toBe('view published');
  });
});

describe('the view builder keeps', () => {
  it('the draft holds the words', async () => {
    const server = new Server();
    const drafts = new Drafts();
    const store = await opened(server, drafts);
    store.setCopy(TITLE, 'Administration');
    page(store, 'Mine');
    store.dispose();
    expect([...drafts.items.keys()]).toEqual(['view:v1:u1']);
    const again = await opened(server, drafts);
    expect(again.get().dirty).toBe(false);
    again.session?.restore();
    expect(again.copyText(TITLE)).toBe('Administration');
    expect(again.get().view.displayName).toBe('Mine');
    await again.save();
    expect(server.writes).toEqual([`word ${TITLE}`, 'view displayName']);
    expect(drafts.items.size).toBe(0);
  });

  it('undo covers a word, before and after a save', async () => {
    const server = new Server();
    const store = await opened(server);
    store.setCopy(TITLE, 'Administration');
    store.session?.undo();
    expect(store.copyText(TITLE)).toBe('Setup');
    expect(store.get().dirty).toBe(false);
    store.session?.redo();
    await store.save();
    store.session?.undo();
    expect(store.copyText(TITLE)).toBe('Setup');
    await store.save();
    expect(server.words[TITLE]).toBe('Setup');
  });
});
