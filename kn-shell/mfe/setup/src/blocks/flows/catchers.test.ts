import { describe, expect, it } from 'vitest';
import { errorNamesFor, errorsOf, parseErrors } from './catchers.ts';
import type { Tool } from './parameters.ts';

const tool = (kind: string, errors: readonly string[] | null): Tool => ({
  key: 'acc.tool',
  displayName: 'Tool',
  kind,
  errors,
});

const ANY_STATE = [
  'States.ALL',
  'States.Timeout',
  'States.ParametersInvalid',
  'States.PathNotFound',
  'States.ResultTooLarge',
];

describe('catchers', () => {
  it('offers what the engine raises on the state, its tool first', () => {
    expect(errorNamesFor('task', tool('core', ['Record.Invalid']))).toEqual([
      'Record.Invalid',
      ...ANY_STATE,
      'States.TaskFailed',
    ]);
    expect(errorNamesFor('parallel', undefined)).toEqual([...ANY_STATE, 'States.BranchFailed']);
    expect(errorNamesFor('map', undefined)).toEqual([...ANY_STATE, 'States.ItemFailed']);
  });

  it('offers what a subflow or a module raises without listing it, once', () => {
    expect(errorNamesFor('task', tool('flow', null)).slice(0, 2)).toEqual(['Flow.Failed', 'Flow.DepthExceeded']);
    const module = errorNamesFor('task', tool('module', ['Module.Unavailable', 'Acc.Boom']));
    expect(module.slice(0, 3)).toEqual(['Module.Unavailable', 'Acc.Boom', 'Module.Forbidden']);
    expect(new Set(module).size).toBe(module.length);
  });

  it('reads errorEquals and the names typed', () => {
    expect(errorsOf({ errorEquals: ['States.ALL'], next: 'Done' })).toEqual(['States.ALL']);
    expect(errorsOf(undefined)).toEqual([]);
    expect(parseErrors(' Flow.Failed, ,States.Timeout,Flow.Failed')).toEqual(['Flow.Failed', 'States.Timeout']);
  });
});
