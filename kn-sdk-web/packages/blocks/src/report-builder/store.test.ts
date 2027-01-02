import { ApiError } from '@kn/sdk';
import { describe, expect, it, vi } from 'vitest';
import {
  checkedOf,
  FakeTimers,
  fakePort,
  fakeStorage,
  loadedOf,
  ORDERS,
  pivot,
  START,
  settle,
} from '../testing/reportBuilder.ts';
import { reportKey } from './draft.ts';
import { addPart, conditionOn } from './filters.ts';
import { addDataset, addField, changeDataset, datasetAt, type Edit, layoutOf } from './model.ts';
import { type BuilderPort, NotEditable } from './port.ts';
import { CHECK_AFTER_MS } from './run.ts';
import { BuilderStore } from './store.ts';
import type { CardField, Fix, Report } from './types.ts';

const field = (path: string): CardField => ORDERS.fields.find((one) => one.path === path) as CardField;
const stale = () =>
  new ApiError({ kind: 'http', status: 409, errors: [{ status: '409', code: 'STALE_WRITE', title: 'Conflict' }] });

async function open(change: Partial<BuilderPort> = {}, storage = fakeStorage()) {
  const timers = new FakeTimers();
  const onSaved = vi.fn();
  const port = fakePort(change);
  const store = new BuilderStore({
    port,
    timers,
    storage,
    user: 'u1',
    text: (key, params) => (params === undefined ? key : `${key} ${JSON.stringify(params)}`),
    onSaved,
  });
  await store.open('rpt_1');
  await settle();
  return { store, timers, storage, onSaved, port };
}

describe('opening', () => {
  it('shows the report with its data set, checked, run and with its card', async () => {
    const { store } = await open();
    expect(store.state).toMatchObject({ phase: 'ready', dataset: 'orders', runs: { current: true } });
    expect(store.dirty).toBe(false);
    expect(store.catalog()?.card).toBe(ORDERS);
    expect(store.fields().length).toBe(ORDERS.fields.length);
  });

  it.each([
    ['withheld', () => Promise.reject(new NotEditable('withheld'))],
    ['missing', () => Promise.reject(new ApiError({ kind: 'http', status: 404 }))],
    ['failed', () => Promise.reject(new Error('offline'))],
    ['readOnly', async () => loadedOf(START, { actions: ['copy'] })],
  ] as const)('says when it is %s', async (phase, load) => {
    expect((await open({ load })).store.state.phase).toBe(phase);
  });
});

describe('editing', () => {
  it('is undone and done again, and is not saved yet', async () => {
    const { store } = await open();
    expect(store.attempt((report) => addField(report, 'orders', field('quantity')), 'Added')).toBe(true);
    expect(store.state.said.text).toBe('Added');
    expect(store.dirty).toBe(true);
    store.undo();
    expect(store.dirty).toBe(false);
    expect(store.canRedo).toBe(true);
    store.redo();
    expect(store.dirty).toBe(true);
  });

  it('that is refused says why and changes nothing', async () => {
    const { store } = await open();
    expect(store.attempt((report) => addField(report, 'orders', field('amount'), 'rows'))).toBe(false);
    expect(store.state.notice).toEqual({ text: 'blocks.reportBuilder.refused.notKey', tone: 'danger' });
    expect(store.dirty).toBe(false);
  });

  it('asks about a finished filter only, and about nothing when the title changes', async () => {
    const check = vi.fn<BuilderPort['check']>(async (definition) => checkedOf(definition));
    const { store, timers } = await open({ check });
    store.edit((report) => addPart(report, 'orders', [], conditionOn(field('region'))));
    store.rename('Another');
    await timers.pass(CHECK_AFTER_MS);
    expect(check).toHaveBeenCalledTimes(1);
    expect(store.checked).not.toBeNull();
  });

  it('takes a way out of a problem as one step', async () => {
    const { store } = await open();
    const fix: Fix = {
      label: 'By month',
      edits: [{ op: 'replace', path: '/datasets/0/columns/0/bucket', value: 'month' }],
    };
    store.repair(fix);
    expect(store.report?.datasets[0]).toMatchObject({ columns: [{ bucket: 'month' }] });
    store.undo();
    expect(store.dirty).toBe(false);
  });
});

describe('saving (R3)', () => {
  const edited = (report: Report): Report => changeDataset(report, 'orders', { title: 'Mine' });

  it('sends what is written with the version it began from', async () => {
    const update = vi.fn<BuilderPort['update']>(async (id, _, written) => ({ id, etag: '"2"', written }));
    const { store, storage } = await open({ update });
    await store.save();
    expect(update).not.toHaveBeenCalled();
    store.edit(edited);
    expect(storage.kept.size).toBe(1);
    await store.save();
    expect(update.mock.calls[0]?.slice(0, 2)).toEqual(['rpt_1', '"1"']);
    expect(store.dirty).toBe(false);
    expect(store.savedAt).not.toBeNull();
    expect(storage.kept.size).toBe(0);
    expect(store.canUndo).toBe(true);
  });

  it('asks a new report for its title, and gives it its address', async () => {
    const { store, onSaved, storage } = await open();
    store.begin({ title: '', description: null, definition: START });
    await store.save();
    expect(store.state.naming).toBe('first');
    await store.create('Orders by region', 'For Monday');
    expect(onSaved).toHaveBeenCalledWith('rpt_2');
    expect(store.state).toMatchObject({ id: 'rpt_2', naming: null });
    expect(store.dirty).toBe(false);
    expect(storage.kept.size).toBe(0);
  });

  it('opens the first problem instead', async () => {
    const problem = { code: 'X', pointer: '/datasets/0/values/0', detail: 'No such field', severity: 'error' as const };
    const update = vi.fn<BuilderPort['update']>();
    const { store, timers } = await open({
      update,
      check: async (definition) => checkedOf(definition, { valid: false, problems: [problem] }),
    });
    store.edit(edited);
    await timers.pass(CHECK_AFTER_MS);
    store.go('layout');
    await store.save();
    expect(update).not.toHaveBeenCalled();
    expect(store.state).toMatchObject({
      screen: 'data',
      selected: { kind: 'chip', place: { shelf: 'values', index: 0 } },
      notice: { text: 'No such field' },
    });
  });

  it('goes through when only something else of it changed meanwhile', async () => {
    const update = vi
      .fn<BuilderPort['update']>()
      .mockRejectedValueOnce(stale())
      .mockImplementation(async (id, _, written) => ({ id, etag: '"8"', written, actions: [] }));
    let etag = '"1"';
    const { store } = await open({ update, load: async () => loadedOf(START, { etag }) });
    etag = '"7"';
    store.edit(edited);
    await store.save();
    expect(update.mock.calls.map((call) => call[1])).toEqual(['"1"', '"7"']);
    expect(store.dirty).toBe(false);
  });

  it('asks when somebody else changed it: theirs, which can be undone, or a copy', async () => {
    let theirs = START;
    const { store } = await open({
      update: async () => Promise.reject(stale()),
      load: async () => loadedOf(theirs, { etag: '"9"' }),
    });
    theirs = changeDataset(START, 'orders', { title: 'Theirs' });
    store.edit(edited);
    await store.save();
    expect(store.session?.state.conflict?.theirs.value.definition).toBe(theirs);
    store.session?.takeTheirs();
    expect(datasetAt(store.report as Report, 'orders')?.title).toBe('Theirs');
    expect(store.dirty).toBe(false);
    store.undo();
    expect(datasetAt(store.report as Report, 'orders')?.title).toBe('Mine');
  });

  it('a copy of mine is a new report, and theirs stays as it is (p8/45 R8)', async () => {
    const create = vi.fn(fakePort().create);
    const update = vi.fn<BuilderPort['update']>(() => Promise.reject(stale()));
    let theirs = START;
    const { store, storage, onSaved } = await open({
      create,
      update,
      load: async () => loadedOf(theirs, { etag: '"9"', shared: true }),
    });
    theirs = changeDataset(START, 'orders', { title: 'Theirs' });
    store.edit(edited);
    await store.save();
    store.copy();
    expect(store.session?.state.conflict).toBeNull();
    expect(store.state.naming).toBe('copy');
    await store.create('Orders (copy)', null);
    expect(create.mock.calls[0]?.[0]).toMatchObject({
      title: 'Orders (copy)',
      definition: { datasets: [{ title: 'Mine' }] },
    });
    expect(update).toHaveBeenCalledTimes(1);
    expect(onSaved).toHaveBeenCalledWith('rpt_2');
    expect(store.state).toMatchObject({ id: 'rpt_2', shared: false, naming: null });
    expect([store.dirty, storage.kept.size]).toEqual([false, 0]);
  });

  it('keeps what the server refused', async () => {
    const refusal = new ApiError({ kind: 'http', status: 400, errors: [{ status: '400', detail: 'Too long' }] });
    const { store } = await open({ update: async () => Promise.reject(refusal) });
    store.edit(edited);
    await store.save();
    expect(store.state).toMatchObject({ notice: { text: 'Too long' } });
    expect(store.saving).toBe(false);
    expect(store.dirty).toBe(true);
  });

  it('leaves what was typed while it was under way', async () => {
    let answer: (() => void) | undefined;
    const { store } = await open({
      update: (id, _, written) =>
        new Promise((resolve) => {
          answer = () => resolve({ id, etag: '"2"', written });
        }),
    });
    store.edit(edited);
    const saving = store.save();
    store.rename('Later');
    answer?.();
    await saving;
    expect(store.written?.title).toBe('Later');
    expect(store.dirty).toBe(true);
  });
});

describe('a kept draft (R4)', () => {
  it('is offered after a reload, and taken up as one step or left', async () => {
    const first = await open();
    first.store.rename('Kept');
    const again = await open({}, first.storage);
    expect(again.store.session?.state.offered?.changes.title).toBe('Kept');
    again.store.session?.restore();
    expect(again.store.written?.title).toBe('Kept');
    again.store.undo();
    expect(again.store.dirty).toBe(false);

    first.store.rename('Kept again');
    const left = await open({}, first.storage);
    left.store.session?.discardDraft();
    expect(first.storage.kept.has(reportKey('rpt_1', 'u1'))).toBe(false);
  });
});

describe('the page (R21)', () => {
  it('is written into the report with the first edit, once said, and given back', async () => {
    const { store } = await open();
    expect(store.automatic).toBe(true);
    store.arrange((blocks) => [...blocks, pivot('block-9', 'orders')]);
    expect(layoutOf(store.report as Report)?.map(({ id }) => id)).toEqual(['block-1', 'block-9']);
    expect(store.state.notice).toEqual({ text: 'blocks.reportBuilder.layout.taken', tone: 'info' });
    store.arrange((blocks) => blocks.slice(0, 1));
    expect(store.state.notice).toBeNull();
    store.arrangeAutomatically();
    expect(store.automatic).toBe(true);
  });

  it('takes the blocks of a data set that was added, as part of adding it', async () => {
    const { store, timers } = await open();
    store.arrange((blocks) => [...blocks]);
    const steps = store.session?.state.history.past.length;
    store.attempt((report) => addDataset(report, START) as Edit);
    store.added('orders_2');
    await timers.pass(CHECK_AFTER_MS);
    expect(layoutOf(store.report as Report)).toHaveLength(2);
    expect(store.session?.state.history.past.length).toBe((steps ?? 0) + 1);
  });
});

describe('a new report (R2, R4, R5)', () => {
  const begun = (change: Partial<BuilderPort> = {}, storage = fakeStorage()) =>
    new BuilderStore({
      port: fakePort(change),
      timers: new FakeTimers(),
      storage,
      user: 'u1',
      text: (key) => key,
    });

  it('begins with what a source gives, and is kept until it is saved', async () => {
    const storage = fakeStorage();
    const store = begun({}, storage);
    await store.startFrom(async () => START);
    expect(store.state.phase).toBe('ready');
    store.rename('Mine');
    expect(store.session?.atRisk).toBe(true);
    const again = begun({}, storage);
    expect(again.keptNew()?.title).toBe('Mine');
    again.continueNew();
    expect(again.written?.title).toBe('Mine');
  });

  it('keeps the question open when the source is gone or does not answer', async () => {
    const store = begun();
    await store.startFrom(async () => null);
    expect(store.state).toMatchObject({ phase: 'start', notice: { text: 'blocks.reportBuilder.start.gone' } });
    // A name that is no collection of this person's is answered 404.
    await store.startFrom(() => Promise.reject(new ApiError({ kind: 'http', status: 404 })));
    expect(store.state.notice?.text).toBe('blocks.reportBuilder.start.gone');
    await store.startFrom(() => Promise.reject(new Error('offline')));
    expect(store.state).toMatchObject({ phase: 'start', notice: { text: 'blocks.reportBuilder.start.failed' } });
  });

  it("takes up the model's draft over an open report as one step", async () => {
    const drafted = { ...START, datasets: [{ ...START.datasets[0], title: 'Drafted' }] } as unknown as Report;
    const { store } = await open({
      draft: async (id) => ({ id, status: 'completed', question: 'q', title: 'Drafted', definition: drafted }),
    });
    await store.takeDraft('rpd_1');
    expect(store.written).toMatchObject({ title: 'Orders by region', definition: drafted });
    store.undo();
    expect(store.report).toEqual(START);
  });

  it('says when that draft is gone', async () => {
    const { store } = await open({ draft: () => Promise.reject(new ApiError({ kind: 'http', status: 404 })) });
    await store.takeDraft('rpd_1');
    expect(store.report).toEqual(START);
    expect(store.state.notice?.text).toBe('blocks.reportBuilder.ask.gone');
  });
});
