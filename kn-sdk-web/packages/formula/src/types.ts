/** Exact numeric results with more than fifteen significant digits are strings. */
export type FormulaValue =
  | null
  | boolean
  | number
  | string
  | readonly FormulaValue[]
  | { readonly [key: string]: FormulaValue };
/** Own data properties of one immutable record snapshot. */
export type FormulaValues = Readonly<Record<string, FormulaValue | undefined>>;
/** Logical context type; numeric strings are numeric only when declared NUMBER. */
export type FormulaValueType =
  | 'TEXT'
  | 'NUMBER'
  | 'BOOLEAN'
  | 'DATE'
  | 'DATETIME'
  | 'JSON'
  | 'MONEY'
  | 'NULL'
  | 'UNKNOWN';
export type FormulaFieldSchema = Readonly<
  Record<string, { readonly type: Exclude<FormulaValueType, 'NULL' | 'UNKNOWN'>; readonly nullable?: boolean }>
>;
/** One `fx-rates` row (kn-dev spec p10/03 R13): one unit of `base` is `rate` units of `quote`. */
export interface FormulaRateRow {
  readonly base: string;
  readonly quote: string;
  readonly rate: string;
  readonly source: string;
  readonly validFrom: string;
  readonly validTo?: string;
}
export interface FormulaEnvironment {
  readonly now: string;
  readonly tz: string;
  /** Currency code to ISO 4217 exponent (spec p10/03 R21): `MONEY()` and `CONVERT()` need it. */
  readonly currencies?: Readonly<Record<string, number>>;
  /** The rates `CONVERT` and `FXRATE` resolve against (R15). */
  readonly rates?: readonly FormulaRateRow[];
  /** The default rate source (the setting `money.fx.default-source`). */
  readonly defaultSource?: string;
}
export interface FormulaLimits {
  readonly maxExpressionBytes: number;
  readonly maxNesting: number;
  readonly maxEvaluationSteps: number;
  readonly maxOutputBytes: number;
}
export type FormulaDiagnosticCode =
  | 'SYNTAX'
  | 'UNKNOWN_FIELD'
  | 'UNKNOWN_FUNCTION'
  | 'ARITY'
  | 'TYPE'
  | 'RETURN_TYPE'
  | 'CYCLE'
  | 'LIMIT'
  | 'DIVISION_BY_ZERO'
  | 'OVERFLOW'
  | 'INVALID_REGEX'
  | 'INVALID_DATE'
  | 'DEPENDENCY_ERROR'
  | 'PRIOR_VALUE_UNAVAILABLE'
  | 'MONEY_ROUNDING_REQUIRED'
  | 'MONEY_ROUNDING_MODE'
  | 'MONEY_CURRENCIES_UNAVAILABLE'
  | 'MONEY_CURRENCY_MISMATCH'
  | 'MONEY_SCALE'
  | 'MONEY_CURRENCY'
  | 'FX_RATE_NOT_FOUND'
  | 'FX_SOURCE_REQUIRED'
  | 'LOOKUP_UNAVAILABLE'
  | 'LOOKUP_LITERAL'
  | 'LOOKUP_TABLE_SCOPE'
  | 'LOOKUP_KEY_MISMATCH'
  | 'LOOKUP_NO_UNIQUE_KEY'
  | 'LOOKUP_FIELD_TYPE'
  | 'LOOKUP_ASOF_TYPE'
  | 'LOOKUP_KEY_TYPE'
  | 'LOOKUP_LIMIT'
  | 'LOOKUP_NESTED'
  | 'LOOKUP_NOT_READABLE'
  | 'LOOKUP_NOT_FOUND'
  | 'LOOKUP_TIMEOUT'
  | 'LOOKUP_AMBIGUOUS'
  | 'DECIDE_UNAVAILABLE'
  | 'CALENDAR_UNAVAILABLE'
  | 'DECIDE_LITERAL'
  | 'DECIDE_INPUTS'
  | 'DECIDE_INPUT_TYPE'
  | 'DECIDE_COLLECT'
  | 'DECIDE_TABLE'
  | 'DECISION_PURE'
  | 'DECISION_NO_MATCH'
  | 'DECISION_AMBIGUOUS'
  | 'DECISION_LIMIT'
  | 'DECISION_INPUT_INVALID';
export interface FormulaDiagnostic {
  readonly code: FormulaDiagnosticCode;
  readonly message: string;
  readonly position?: number;
}
export interface FormulaCheck {
  readonly valid: boolean;
  readonly inferredType: FormulaValueType | null;
  readonly nullable: boolean;
  readonly fieldRefs: readonly string[];
  readonly diagnostics: readonly FormulaDiagnostic[];
}
export interface FormulaMetadata {
  readonly engineVersion: string;
  readonly tzdbVersion: string;
}
export interface FormulaResult {
  readonly value: FormulaValue;
  readonly error?: FormulaDiagnostic;
}
export interface FormulaInitialization {
  readonly limits?: Partial<FormulaLimits>;
}
const compiledBrand: unique symbol = Symbol('kn.formula.compiled');
export interface CompiledFormula {
  readonly [compiledBrand]: true;
  readonly inferredType: FormulaValueType;
  readonly nullable: boolean;
  readonly fieldRefs: readonly string[];
  dispose(): void;
}
export interface FormulaEngine {
  readonly metadata: FormulaMetadata;
  readonly limits: FormulaLimits;
  compile(expression: string, fieldSchema?: FormulaFieldSchema): CompiledFormula;
  check(expression: string, fieldSchema?: FormulaFieldSchema): FormulaCheck;
  extractFieldRefs(expression: string): readonly string[];
  evaluate(compiled: CompiledFormula, values: FormulaValues, environment: FormulaEnvironment): FormulaValue;
  evaluateBoolean(compiled: CompiledFormula, values: FormulaValues, environment: FormulaEnvironment): boolean;
  evaluateMany(
    compiled: CompiledFormula,
    values: readonly FormulaValues[],
    environment: FormulaEnvironment,
  ): readonly FormulaResult[];
  dispose(): void;
}
/** Internal transport-independent handle construction. No numeric handle is exposed. */
export function opaqueCompiled(properties: Omit<CompiledFormula, typeof compiledBrand>): CompiledFormula {
  return Object.freeze({ ...properties, [compiledBrand]: true as const });
}
/** Bounded callable diagnostics over fixed embedded fixtures; accepts no user data/handles. */
export interface FormulaConformance {
  readonly passed: boolean;
  readonly failureCount: number;
  readonly diagnostics: readonly string[];
  readonly files: readonly { readonly file: string; readonly total: number; readonly passed: number }[];
}
