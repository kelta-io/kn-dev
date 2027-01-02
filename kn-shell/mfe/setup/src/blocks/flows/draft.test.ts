import { EditSession } from '@kn/blocks/design';
import { ApiError } from '@kn/sdk';
import { describe, expect, it } from 'vitest';
import { changedAttributes, changedDraft, type Draft, draftOf, flowPort, mergedDraft, readOf } from './draft.ts';

const DEFINITION = { startAt: 'A', states: { A: { type: 'succeed' } } };
const STORED = {
  name: 'orders',
  displayName: 'Orders',
  description: null,
  active: false,
  definition: DEFINITION,
  layout: { version: 1, positions: { '/states/A': { x: 1, y: 2 } } },
};

/** A flow as the server keeps it. */
function server(stored: object = STORED) {
  const flow = { attributes: stored as Record<string, unknown>, version: 1 };
  const patches: { ifMatch?: string; attributes: Record<string, unknown> }[] = [];
  const answer = () => ({ data: { data: { id: 'f1', attributes: flow.attributes } }, etag: `"${flow.version}"` });
  const api = {
    get: async () => answer(),
    patch: async (_path: string, body: { data: { attributes: object } }, options: { ifMatch?: string }) => {
      patches.push({ ...options, attributes: body.data.attributes as Record<string, unknown> });
      if (options.ifMatch !== `"${flow.version}"`) {
        throw new ApiError({ kind: 'http', status: 409, errors: [{ code: 'STALE_WRITE' }] });
      }
      flow.attributes = { ...flow.attributes, ...body.data.attributes };
      flow.version += 1;
      return answer();
    },
  };
  const port = flowPort(api as never, 'f1');
  const session = new EditSession<Draft>(
    { port, storage: window.sessionStorage, now: () => 0 },
    readOf({ id: 'f1', attributes: flow.attributes, etag: '"1"' }),
    { key: 'flow:f1:u1' },
  );
  const theirs = (change: object) => {
    flow.attributes = { ...flow.attributes, ...change };
    flow.version += 1;
  };
  return { flow, patches, session, theirs };
}
const described = (description: string) => (now: Draft) => ({
  ...now,
  attributes: { ...now.attributes, description },
});

describe('a flow’s draft', () => {
  it('a save sends the changed attributes only', () => {
    expect(
      changedAttributes(
        { displayName: 'a', description: 'x', name: 'n' },
        { displayName: 'a', description: 'y', name: 'm' },
      ),
    ).toEqual({ description: 'x' });
    expect(changedAttributes({ definition: { b: 1, a: 2 } }, { definition: { a: 2, b: 1 } })).toEqual({});
    expect(changedAttributes({}, { description: 'y' })).toEqual({ description: null });
  });

  it('is changed by where a state stands, and not by a position of none', () => {
    const base = draftOf(STORED);
    expect(changedDraft(base, draftOf({ ...STORED, active: true, updatedAt: 'later' }))).toBeNull();
    expect(
      changedDraft({ ...base, positions: { ...base.positions, '/states/Gone': { x: 1, y: 1 } } }, base),
    ).toBeNull();
    const moved = { ...base, positions: { '/states/A': { x: 9, y: 2 } } };
    expect(changedDraft(moved, base)).toEqual({ positions: moved.positions });
  });

  it('a removed attribute stays removed over another version', () => {
    const merged = mergedDraft(draftOf({ ...STORED, description: 'theirs', displayName: 'Theirs' }), {
      attributes: { description: null },
    });
    expect(merged.attributes.description).toBeUndefined();
    expect(merged.attributes.displayName).toBe('Theirs');
  });

  it('a refused draft survives a reload in the tab, and the layout goes with a move', async () => {
    const { session, patches } = server();
    session.edit((now) => ({ ...now, positions: { '/states/A': { x: 30.4, y: 2 } } }), true);
    expect(window.sessionStorage.getItem('flow:f1:u1')).not.toBeNull();
    expect(server().session.state.offered?.changes.positions).toEqual({ '/states/A': { x: 30.4, y: 2 } });
    expect(await session.save()).toBe('saved');
    expect(patches[0]?.attributes).toEqual({ layout: { version: 1, positions: { '/states/A': { x: 30, y: 2 } } } });
    expect(session.dirty).toBe(false);
    expect(window.sessionStorage.getItem('flow:f1:u1')).toBeNull();
  });

  it('turns the flow on over a version that changed nothing the designer shows', async () => {
    const { session, patches, theirs, flow } = server();
    theirs({ retries: 3 });
    expect(await session.save({ active: true })).toBe('saved');
    expect(patches.map(({ ifMatch }) => ifMatch)).toEqual(['"1"', '"2"']);
    expect([flow.attributes.active, session.state.base?.stored.active]).toEqual([true, true]);
  });

  it('saves mine over another version and keeps what else the other changed', async () => {
    const { session, theirs, flow } = server();
    theirs({ displayName: 'Theirs' });
    session.edit(described('Mine'));
    expect(await session.save()).toBe('conflict');
    expect(await session.saveMine()).toBe('saved');
    expect(flow.attributes).toMatchObject({ displayName: 'Theirs', description: 'Mine' });
  });
});
