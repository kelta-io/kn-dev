/**
 * The client half of validation rules (spec p2/26 → Client evaluation): a form's early answer.
 * The server evaluates every rule regardless, so anything that stops a rule here (the engine not
 * loading, a compile failure, an evaluation failure) skips that rule and leaves the decision to
 * the server. `@kn/formula` loads only for a form whose definition lists rules.
 */

import type { CompiledFormula, FormulaEngine, FormulaFieldSchema, FormulaValue, FormulaValues } from '@kn/formula';
import type { CollectionSchema, CollectionSchemaField } from '@kn/sdk';
import type { FieldTypeEntry } from '@kn/sdk/react';
import { relatedPaths } from './formula/surfaces.ts';
import { type FormulaLoader, loadSharedFormula } from './view-runtime/formula.ts';

export type ClientRule = NonNullable<CollectionSchema['validationRules']>[number];

export interface RuleFailure {
  readonly rule: string;
  readonly message: string;
  readonly field: string | null;
  readonly severity: ClientRule['severity'];
}

export type StorageTypeOf = (field: CollectionSchemaField) => FieldTypeEntry['storageType'];
type FormulaType = FormulaFieldSchema[string]['type'];

function formulaType(field: CollectionSchemaField, storageTypeOf: StorageTypeOf): FormulaType {
  if (field.returnType !== undefined && field.returnType !== null) {
    return field.returnType;
  }
  switch (storageTypeOf(field)) {
    case 'integer':
    case 'float':
    case 'decimal':
      return 'NUMBER';
    case 'boolean':
      return 'BOOLEAN';
    case 'date':
      return 'DATE';
    case 'datetime':
      return 'DATETIME';
    // Kn-dev spec p10/03 R16: a money field reads as a money value.
    case 'money':
      return 'MONEY';
    case 'json':
    case 'bytes':
    case 'vector':
      return 'JSON';
    default:
      return 'TEXT';
  }
}

export function formulaSchema(
  fields: readonly CollectionSchemaField[],
  storageTypeOf: StorageTypeOf,
): FormulaFieldSchema {
  return Object.fromEntries(
    fields.map((field) => [field.name, { type: formulaType(field, storageTypeOf), nullable: true }]),
  );
}

export interface RuleCheck {
  readonly schema: CollectionSchema;
  /** The record as stage 8a would see it: an update's loaded record merged with the form. */
  readonly values: Readonly<Record<string, unknown>>;
  readonly create: boolean;
  readonly storageTypeOf: StorageTypeOf;
  readonly load?: FormulaLoader;
  /** The browser's clock; a test sets it. */
  readonly now?: () => Date;
}

// The browser has neither the stored before image (p2/47 R20) nor the tenant calendar (p10/20 R26).
// A path through a relationship reads a record the form does not hold: the server's too (p8/40 R52).
const SERVER_RULE_CALL =
  /\b(?:PRIORVALUE|ISCHANGED|ISWORKINGDAY|ADDWORKINGDAYS|ROLLDATE|WORKINGDAYSBETWEEN|CUTOFFREACHED)\s*\(/i;
const STRING_LITERAL = /"(?:[^"\\]|\\.)*"|'(?:[^'\\]|\\.)*'/g;

/** The rules of `check.schema` that fail for `check.values`, `ERROR` and `WARNING` alike. */
export async function failedClientRules(check: RuleCheck): Promise<readonly RuleFailure[]> {
  const applying = (check.schema.validationRules ?? []).filter(
    (rule) =>
      (rule.evaluateOn === 'CREATE_AND_UPDATE' || rule.evaluateOn === (check.create ? 'CREATE' : 'UPDATE')) &&
      !SERVER_RULE_CALL.test(rule.errorConditionFormula.replace(STRING_LITERAL, ' ')) &&
      relatedPaths(rule.errorConditionFormula).length === 0,
  );
  const zone = check.schema.formulaTimeZone;
  if (applying.length === 0 || zone === undefined) {
    return [];
  }
  const load = check.load ?? loadSharedFormula;
  let engine: Awaited<ReturnType<FormulaLoader>>;
  try {
    engine = await load();
  } catch {
    return [];
  }
  const fieldSchema = formulaSchema(check.schema.fields, check.storageTypeOf);
  const environment = { now: (check.now?.() ?? new Date()).toISOString(), tz: zone };
  const values = check.values as FormulaValues;
  const failures: RuleFailure[] = [];
  for (const rule of applying) {
    let result: FormulaValue;
    try {
      const compiled = engine.compile(rule.errorConditionFormula, fieldSchema);
      try {
        result = engine.evaluate(compiled, values, environment);
      } finally {
        compiled.dispose();
      }
    } catch {
      continue;
    }
    if (result === true) {
      failures.push({
        rule: rule.name,
        message: rule.errorMessage,
        field: rule.errorField,
        severity: rule.severity,
      });
    }
  }
  return failures;
}

/** A field's condition (kn-dev spec p8/13): its `applicableWhen`, when it has one. */
function conditionOf(field: CollectionSchemaField): string | null {
  const condition = field.applicableWhen?.trim() ?? '';
  return condition === '' ? null : condition;
}

/** Whether a field of `schema` has a condition, so its form needs the formula engine. */
export function hasConditions(schema: CollectionSchema): boolean {
  return schema.fields.some((field) => conditionOf(field) !== null);
}

function isBlank(value: unknown): boolean {
  return value === null || value === undefined || value === '' || (Array.isArray(value) && value.length === 0);
}

export interface ApplicabilityCheck {
  readonly engine: FormulaEngine;
  readonly schema: CollectionSchema;
  /** The record as stage 8a′ would see it: an update's loaded record merged with the form. */
  readonly values: Readonly<Record<string, unknown>>;
  readonly storageTypeOf: StorageTypeOf;
  /** The browser's clock; a test sets it. */
  readonly now?: () => Date;
}

/**
 * The fields that do not apply to `check.values` (kn-dev spec p8/13 R17), in field order: a
 * condition whose result is false or blank. One that does not compile, does not type as BOOLEAN
 * or fails to evaluate applies: the server decides. The form clears a field that does not apply,
 * so a chained condition is evaluated again with those fields null until nothing changes. The
 * same rule as kn-ui-core's `record_form::not_applying`.
 */
export function notApplying(check: ApplicabilityCheck): readonly string[] {
  const conditional = check.schema.fields.flatMap((field) => {
    const condition = conditionOf(field);
    return condition === null ? [] : [{ name: field.name, condition }];
  });
  if (conditional.length === 0) {
    return [];
  }
  const fieldSchema = formulaSchema(check.schema.fields, check.storageTypeOf);
  const environment = {
    now: (check.now?.() ?? new Date()).toISOString(),
    tz: check.schema.formulaTimeZone ?? 'UTC',
  };
  const compiled: { readonly name: string; readonly formula: CompiledFormula }[] = [];
  try {
    for (const { name, condition } of conditional) {
      try {
        const formula = check.engine.compile(condition, fieldSchema);
        if (formula.inferredType === 'BOOLEAN') {
          compiled.push({ name, formula });
        } else {
          formula.dispose();
        }
      } catch {
        // Applies: the server decides.
      }
    }
    let off: readonly string[] = [];
    for (let pass = 0; pass <= compiled.length; pass += 1) {
      const record: Record<string, unknown> = { ...check.values };
      for (const name of off) {
        record[name] = null;
      }
      const next = compiled
        .filter(({ formula }) => {
          try {
            const result = check.engine.evaluate(formula, record as FormulaValues, environment);
            return result === false || isBlank(result);
          } catch {
            return false;
          }
        })
        .map(({ name }) => name);
      if (next.length === off.length && next.every((name, index) => name === off[index])) {
        break;
      }
      off = next;
    }
    return off;
  } finally {
    for (const { formula } of compiled) {
      formula.dispose();
    }
  }
}
