import { describe, expect, it } from 'vitest';
import { machineAt } from './document.ts';
import { layoutForSave, placeMachine, positionsOf } from './layout.ts';

describe('layout', () => {
  it('a save keeps positions of existing states only', () => {
    const definition = { startAt: 'A', states: { A: { type: 'pass', next: 'B' }, B: { type: 'succeed' } } };
    const positions = positionsOf({
      version: 1,
      positions: { '/states/A': { x: 1.4, y: 2 }, '/states/Gone': { x: 0, y: 0 }, '/states/B': { x: 'no', y: 0 } },
    });
    expect(positions).toEqual({ '/states/A': { x: 1.4, y: 2 }, '/states/Gone': { x: 0, y: 0 } });
    expect(layoutForSave(definition, positions)).toEqual({ version: 1, positions: { '/states/A': { x: 1, y: 2 } } });
    expect(positionsOf('nonsense')).toEqual({});
  });

  it('states without a position are laid out', () => {
    const definition = { startAt: 'A', states: { A: { type: 'pass', next: 'B' }, B: { type: 'succeed' } } };
    const placed = placeMachine(machineAt(definition, []), [], { '/states/A': { x: 5, y: 6 } });
    expect(placed.A).toEqual({ x: 5, y: 6 });
    expect(placed.B).toBeDefined();
    expect(Number.isFinite(placed.B?.x)).toBe(true);
  });
});
