import { describe, expect, it } from 'vitest';
import corpus from '../../../../../test/fixtures/flow-corpus.v1.json' with { type: 'json' };
import {
  addBranch,
  addState,
  connect,
  copyStates,
  deleteStates,
  disconnect,
  type Edit,
  type JsonObject,
  machineAt,
  mayDelete,
  moveBranch,
  nameProblem,
  newStateName,
  pasteStates,
  predecessors,
  removeBranch,
  renameState,
  setStart,
  stateOfPointer,
  statePointer,
  statePointers,
} from './document.ts';
import { canonical, change, type Draft, historyOf, redo, undo } from './draft.ts';
import { layoutForSave, positionsOf } from './layout.ts';

const pass = (next: string): JsonObject => ({ type: 'pass', next });

const choiceFlow: JsonObject = {
  startAt: 'Start',
  states: {
    Start: pass('Check'),
    Check: {
      type: 'choice',
      choices: [{ variable: '$.input.n', operator: 'gt', value: 1, next: 'Big' }],
      default: 'Small',
    },
    Big: {
      type: 'task',
      tool: 'flow.invoke',
      parameters: { flow: 'x' },
      catch: [{ errorEquals: ['States.ALL'], next: 'Big' }],
      end: true,
    },
    Small: { type: 'succeed' },
  },
};

describe('document', () => {
  it('every valid corpus document round-trips unchanged', () => {
    const valid = corpus.cases.filter((item) => item.schemaValid);
    expect(valid.length).toBeGreaterThan(0);
    for (const item of valid) {
      const definition = item.definition as JsonObject;
      const before = canonical(definition);
      // A load, a rename and its reverse, and a save: nothing but the names moves.
      const name = Object.keys(machineAt(definition, []).states)[0];
      let edit: Edit = { definition, positions: {} };
      if (name !== undefined) {
        edit = renameState(edit, [], name, 'RoundTrip');
        edit = renameState(edit, [], 'RoundTrip', name);
      }
      expect(canonical(edit.definition), item.name).toBe(before);
      expect(layoutForSave(edit.definition, positionsOf({ version: 1, positions: {} })).positions).toEqual({});
    }
  });

  it('renaming rewrites every transition and the layout key', () => {
    const edit = renameState(
      { definition: choiceFlow, positions: { '/states/Big': { x: 10, y: 20 }, '/states/Small': { x: 1, y: 2 } } },
      [],
      'Big',
      'Large',
    );
    const states = machineAt(edit.definition, []).states;
    expect(JSON.stringify(edit.definition)).not.toContain('"Big"');
    expect((states.Check?.choices as JsonObject[] | undefined)?.[0]?.next).toBe('Large');
    expect(states.Check?.default).toBe('Small');
    expect((states.Large?.catch as JsonObject[] | undefined)?.[0]?.next).toBe('Large');
    expect(edit.positions).toEqual({ '/states/Large': { x: 10, y: 20 }, '/states/Small': { x: 1, y: 2 } });
    const start = renameState({ definition: choiceFlow, positions: {} }, [], 'Start', 'Begin');
    expect(start.definition.startAt).toBe('Begin');
    expect(nameProblem(machineAt(choiceFlow, []), 'Small')).toBe('taken');
    expect(nameProblem(machineAt(choiceFlow, []), '1bad')).toBe('grammar');
    expect(nameProblem(machineAt(choiceFlow, []), 'Small', 'Small')).toBeNull();
  });

  it('next and end stay exclusive', () => {
    const ended = { startAt: 'A', states: { A: { type: 'pass', end: true }, B: { type: 'succeed' } } };
    const linked = connect(ended, [], 'A', 'next', 'B');
    expect(machineAt(linked, []).states.A).toEqual({ type: 'pass', next: 'B' });
    const relinked = connect(linked, [], 'A', 'next', 'A');
    expect(machineAt(relinked, []).states.A).toEqual({ type: 'pass', next: 'A' });
    const unlinked = disconnect(linked, [], 'A', 'next');
    expect(machineAt(unlinked, []).states.A).toEqual({ type: 'pass', end: true });
    expect(machineAt(disconnect(choiceFlow, [], 'Check', 'choice:0'), []).states.Check?.choices).toEqual([]);
    expect(machineAt(disconnect(choiceFlow, [], 'Big', 'catch:0'), []).states.Big?.catch).toBeUndefined();
    expect(machineAt(connect(choiceFlow, [], 'Check', 'default', 'Start'), []).states.Check?.default).toBe('Start');
  });

  it('deleting removes transitions and ends predecessors', () => {
    const machine = machineAt(choiceFlow, []);
    expect(predecessors(machine, ['Big'])).toEqual(['Check', 'Big'].filter((name) => name !== 'Big'));
    expect(mayDelete(machine, ['Start'])).toBe(false);
    const edit = deleteStates(
      { definition: choiceFlow, positions: { '/states/Big': { x: 0, y: 0 } } },
      [],
      ['Big', 'Small'],
    );
    const states = machineAt(edit.definition, []).states;
    expect(Object.keys(states)).toEqual(['Start', 'Check']);
    expect(states.Check).toEqual({ type: 'choice', choices: [] });
    expect(edit.positions).toEqual({});
    const middle = deleteStates(
      {
        definition: { startAt: 'Start', states: { Start: pass('Middle'), Middle: { type: 'pass', end: true } } },
        positions: {},
      },
      [],
      ['Middle'],
    );
    expect(machineAt(middle.definition, []).states).toEqual({ Start: { type: 'pass', end: true } });
    const start = deleteStates({ definition: choiceFlow, positions: {} }, [], ['Start']);
    expect(start.definition).toBe(choiceFlow);
  });

  it('new names are the lowest free across the definition', () => {
    const nested = {
      startAt: 'Pass1',
      states: {
        Pass1: pass('Fan'),
        Fan: {
          type: 'parallel',
          branches: [{ startAt: 'Pass2', states: { Pass2: { type: 'pass', end: true } } }],
          end: true,
        },
      },
    };
    expect(newStateName(nested, 'pass')).toBe('Pass3');
    expect(newStateName(nested, 'task')).toBe('Task1');
    const added = addState(nested, [], 'pass', { after: 'Pass1' });
    expect(added.name).toBe('Pass3');
    const states = machineAt(added.definition, []).states;
    expect(states.Pass1).toEqual({ type: 'pass', next: 'Pass3' });
    expect(states.Pass3).toEqual({ type: 'pass', next: 'Fan' });
    const task = addState(nested, [], 'task', { after: 'Fan', tool: 'flow.invoke' });
    expect(machineAt(task.definition, []).states.Fan?.next).toBe('Task1');
    expect(machineAt(task.definition, []).states.Task1).toEqual({ type: 'task', tool: 'flow.invoke', end: true });
  });

  it('pasted states keep only transitions they can', () => {
    const source = {
      startAt: 'A',
      states: { A: pass('B'), B: { type: 'pass', next: 'Gone' }, Gone: { type: 'succeed' } },
    };
    const clip = copyStates(machineAt(source, []), ['A', 'B']);
    const target = { startAt: 'A', states: { A: { type: 'pass', end: true } } };
    const pasted = pasteStates(target, [], clip);
    expect(pasted.names).toEqual(['A1', 'B']);
    const states = machineAt(pasted.definition, []).states;
    expect(states.A1).toEqual({ type: 'pass', next: 'B' });
    expect(states.B).toEqual({ type: 'pass', end: true });
    expect(states.A).toEqual({ type: 'pass', end: true });
  });

  it('undo and redo restore the draft', () => {
    const first: Draft = { attributes: { definition: choiceFlow, description: 'one' }, positions: {} };
    const second: Draft = { attributes: { definition: choiceFlow, description: 'two' }, positions: {} };
    let history = change(historyOf(first), second);
    expect(change(history, second)).toBe(history);
    history = undo(history);
    expect(history.present).toBe(first);
    history = redo(history);
    expect(history.present).toBe(second);
    let deep = historyOf(first);
    for (let n = 0; n < 150; n += 1) {
      deep = change(deep, { attributes: { description: String(n) }, positions: {} });
    }
    expect(deep.past).toHaveLength(100);
  });

  it('branches and iterators are edited at their pointers', () => {
    const definition = {
      startAt: 'Fan',
      states: {
        Fan: { type: 'parallel', branches: [{ startAt: 'A', states: { A: { type: 'pass', end: true } } }], end: true },
        Each: { type: 'map', iterator: { startAt: 'B', states: { B: { type: 'succeed' } } }, end: true },
      },
    };
    const branch = ['states', 'Fan', 'branches', '0'];
    const added = addState(definition, branch, 'pass', { after: 'A' });
    expect(machineAt(added.definition, branch).states.A).toEqual({ type: 'pass', next: added.name });
    expect(statePointer(branch, 'A')).toBe('/states/Fan/branches/0/states/A');
    expect(statePointers(definition)).toEqual(
      new Set(['/states/Fan', '/states/Fan/branches/0/states/A', '/states/Each', '/states/Each/iterator/states/B']),
    );
    const two = addBranch(definition, [], 'Fan');
    expect((machineAt(two, []).states.Fan?.branches as unknown[] | undefined)?.length).toBe(2);
    const moved = moveBranch(two, [], 'Fan', 0, 1);
    expect(machineAt(moved, ['states', 'Fan', 'branches', '1']).startAt).toBe('A');
    expect((machineAt(removeBranch(two, [], 'Fan', 1), []).states.Fan?.branches as unknown[] | undefined)?.length).toBe(
      1,
    );
    expect(removeBranch(definition, [], 'Fan', 0)).toBe(definition);
    const started = setStart(definition, ['states', 'Each', 'iterator'], 'B');
    expect(machineAt(started, ['states', 'Each', 'iterator']).startAt).toBe('B');
    expect(stateOfPointer(definition, '/states/Fan/branches/0/states/A/next')).toEqual({
      path: branch,
      name: 'A',
      member: '/next',
    });
    expect(stateOfPointer(definition, '/startAt')).toBeNull();
  });
});

it('inserts a state on only the requested choice branch and preserves its destination', () => {
  const original = machineAt(choiceFlow, []).states.Check ?? {};
  const { definition, name } = addState(choiceFlow, [], 'pass', { after: 'Check', exit: 'default' });
  const states = machineAt(definition, []).states;
  expect(states.Check).toEqual({ ...original, default: name });
  expect(states[name]).toEqual({ type: 'pass', next: original.default });
});
