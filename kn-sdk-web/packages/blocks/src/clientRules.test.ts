import type { FormulaEngine } from '@kn/formula';
import { describe, expect, it, vi } from 'vitest';
import { failedClientRules, hasConditions, notApplying } from './clientRules.ts';
import { field, TASKS } from './testing/fixtures.ts';

const RULE = {
  name: 'r',
  errorConditionFormula: 'true',
  errorMessage: 'No',
  errorField: null,
  evaluateOn: 'CREATE_AND_UPDATE',
  severity: 'ERROR',
} as const;

const schema = { ...TASKS, validationRules: [RULE], formulaTimeZone: 'UTC' };

describe('failedClientRules', () => {
  it('skips every rule when the engine does not load', async () => {
    const load = vi.fn().mockRejectedValue(new Error('no wasm'));
    const failed = await failedClientRules({ schema, values: {}, create: true, storageTypeOf: () => 'text', load });
    expect(failed).toEqual([]);
    expect(load).toHaveBeenCalledOnce();
  });

  it('never loads the engine without a rule that applies', async () => {
    const load = vi.fn();
    await failedClientRules({
      schema: { ...schema, validationRules: [{ ...RULE, evaluateOn: 'UPDATE' }] },
      values: {},
      create: true,
      storageTypeOf: () => 'text',
      load,
    });
    await failedClientRules({ schema: TASKS, values: {}, create: true, storageTypeOf: () => 'text', load });
    expect(load).not.toHaveBeenCalled();
  });

  it('types a money field as money (kn-dev spec p10/03 R16)', async () => {
    const compile = vi.fn().mockReturnValue({ dispose: vi.fn() });
    const evaluate = vi.fn().mockReturnValue(false);
    await failedClientRules({
      schema: { ...schema, fields: [field('fee', 'MONEY')] },
      values: {},
      create: true,
      storageTypeOf: () => 'money',
      load: async () => ({ compile, evaluate }) as never,
    });
    expect(compile.mock.calls[0]?.[1]).toMatchObject({ fee: { type: 'MONEY', nullable: true } });
  });

  it('a rule that reads a related field is left to the server (kn-dev spec p8/40 R52)', async () => {
    const load = vi.fn();
    const rule = { ...RULE, errorConditionFormula: 'owner.active = false' };
    const values = {};
    await failedClientRules({
      schema: { ...schema, validationRules: [rule] },
      values,
      create: true,
      storageTypeOf: () => 'text',
      load,
    });
    expect(load).not.toHaveBeenCalled();
    // A dot in text or in a number is no path.
    load.mockRejectedValue(new Error('no wasm'));
    await failedClientRules({
      schema: { ...schema, validationRules: [{ ...RULE, errorConditionFormula: "title = 'a.b' AND estimate > 1.5" }] },
      values,
      create: true,
      storageTypeOf: () => 'text',
      load,
    });
    expect(load).toHaveBeenCalledOnce();
  });

  it('a prior-value rule is skipped', async () => {
    const compile = vi.fn().mockReturnValue({ dispose: vi.fn() });
    const evaluate = vi.fn().mockReturnValue(true);
    const prior = (errorConditionFormula: string) => ({ ...RULE, name: errorConditionFormula, errorConditionFormula });
    const failed = await failedClientRules({
      schema: {
        ...schema,
        validationRules: [
          prior('estimate < PRIORVALUE(estimate)'),
          prior('ischanged (title)'),
          prior('NOT(ISCHANGED(title))'),
        ],
      },
      values: {},
      create: false,
      storageTypeOf: () => 'text',
      load: async () => ({ compile, evaluate }) as never,
    });
    // The server judges every one of them; the form never compiles them.
    expect(failed).toEqual([]);
    expect(compile).not.toHaveBeenCalled();
    // A rule beside them still runs.
    const beside = await failedClientRules({
      schema: { ...schema, validationRules: [prior('estimate < PRIORVALUE(estimate)'), { ...RULE, name: 'plain' }] },
      values: {},
      create: false,
      storageTypeOf: () => 'text',
      load: async () => ({ compile, evaluate }) as never,
    });
    expect(beside.map((failure) => failure.rule)).toEqual(['plain']);
  });

  it('defers calendar calls to the server while evaluating ordinary rules', async () => {
    const compile = vi.fn().mockReturnValue({ dispose: vi.fn() });
    const evaluate = vi.fn().mockReturnValue(true);
    const calls = [
      'isworkingday (due)',
      'ADDWORKINGDAYS(due, 1) = due',
      "ROLLDATE(due, 'following') = due",
      'WORKINGDAYSBETWEEN(due, due) > 1',
      "NOT(CUTOFFREACHED('entry', due))",
    ];
    const literal = "title = 'ISWORKINGDAY(due)'";
    const failed = await failedClientRules({
      schema: {
        ...schema,
        validationRules: [
          ...calls.map((errorConditionFormula) => ({ ...RULE, errorConditionFormula })),
          { ...RULE, name: 'quoted', errorConditionFormula: literal },
        ],
      },
      values: {},
      create: true,
      storageTypeOf: () => 'text',
      load: async () => ({ compile, evaluate }) as never,
    });
    expect(compile).toHaveBeenCalledExactlyOnceWith(literal, expect.anything());
    expect(failed.map((failure) => failure.rule)).toEqual(['quoted']);
  });

  it('evaluates with the browser clock, the tenant zone and typed fields, and a blank result passes', async () => {
    const dispose = vi.fn();
    const compile = vi.fn().mockReturnValue({ dispose });
    const evaluate = vi.fn().mockReturnValue(null);
    const failed = await failedClientRules({
      schema,
      values: { title: 'a' },
      create: false,
      storageTypeOf: (field) => (field.name === 'estimate' ? 'integer' : 'text'),
      load: async () => ({ compile, evaluate }) as never,
      now: () => new Date('2026-11-06T00:00:00Z'),
    });
    expect(failed).toEqual([]);
    expect(compile.mock.calls[0]?.[1].estimate).toEqual({ type: 'NUMBER', nullable: true });
    expect(evaluate.mock.calls[0]?.[2]).toEqual({ now: '2026-11-06T00:00:00.000Z', tz: 'UTC' });
    expect(dispose).toHaveBeenCalledOnce();
  });
});

/** A stand-in engine: `<field> = '<text>'` and `NOT(ISBLANK(<field>))` are BOOLEAN, `<field>` is TEXT. */
function conditionEngine(): FormulaEngine {
  const parse = (expression: string) =>
    /^(\w+) = '([^']*)'$/.exec(expression) ?? /^NOT\(ISBLANK\((\w+)\)\)$/.exec(expression);
  return {
    compile(expression: string) {
      const bare = /^\w+$/.test(expression);
      if (!bare && parse(expression) === null) throw new Error('does not compile');
      return { inferredType: bare ? 'TEXT' : 'BOOLEAN', expression, dispose: vi.fn() };
    },
    evaluate(compiled: { expression: string }, values: Record<string, unknown>) {
      const [, name = '', text] = parse(compiled.expression) ?? [];
      const value = values[name];
      const blank = value === null || value === undefined || value === '';
      if (text === undefined) return !blank;
      return blank ? null : value === text;
    },
  } as unknown as FormulaEngine;
}

describe('notApplying (kn-dev spec p8/13 R17)', () => {
  const conditional = {
    ...TASKS,
    formulaTimeZone: 'UTC',
    fields: [
      field('country', 'STRING'),
      field('ssn', 'STRING', { applicableWhen: "country = 'US'" }),
      field('ssnNote', 'STRING', { applicableWhen: 'NOT(ISBLANK(ssn))' }),
      field('broken', 'STRING', { applicableWhen: 'NOPE(' }),
      field('text', 'STRING', { applicableWhen: 'country' }),
    ],
  };
  const check = (values: Record<string, unknown>) =>
    notApplying({ engine: conditionEngine(), schema: conditional, values, storageTypeOf: () => 'text' });

  it('a blank or false condition does not apply, and a chain follows the field it reads', () => {
    expect(check({ country: 'US', ssn: '1', ssnNote: null })).toEqual([]);
    expect(check({ country: 'GB', ssn: '1', ssnNote: null })).toEqual(['ssn', 'ssnNote']);
    expect(check({ country: null, ssn: null, ssnNote: null })).toEqual(['ssn', 'ssnNote']);
  });

  it('a condition that does not compile or is not BOOLEAN applies', () => {
    expect(check({ country: 'GB' })).not.toContain('broken');
    expect(check({ country: 'GB' })).not.toContain('text');
  });

  it('only a definition with a condition needs the engine', () => {
    expect(hasConditions(conditional)).toBe(true);
    expect(hasConditions(TASKS)).toBe(false);
  });
});
