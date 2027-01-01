/** The surfaces a formula is checked for (kn-dev spec p8/40 R41, R53): formula-check.v1's `usedBy`. */
import type { FormulaCheckRequest } from '@kn/sdk';

export type FormulaUsedBy = NonNullable<FormulaCheckRequest['data']['attributes']['usedBy']>;
/** Also a report's calculated value (kn-dev spec p11/04 R15), which `formula-checks` does not judge. */
export type FormulaSurface = FormulaUsedBy | 'report-value';

/** Where a formula may read through a relationship. */
const RELATED: ReadonlySet<FormulaUsedBy> = new Set([
  'formula-field',
  'validation-rule',
  'derive',
  'page-value',
  'visible-when',
]);

/** Where a related record's change does not run the formula again (R50). */
const STORED: ReadonlySet<FormulaUsedBy> = new Set(['validation-rule', 'derive']);

/** The setting that says how many relationships a formula follows (R44), and its default. */
export const RELATED_DEPTH_SETTING = 'formulas.related.max-depth';
export const RELATED_DEPTH = 2;

/** How many relationships a formula of this surface may follow. */
export const relatedHops = (usedBy: FormulaUsedBy, setting: unknown): number =>
  RELATED.has(usedBy) ? (typeof setting === 'number' ? setting : RELATED_DEPTH) : 0;

export const keepsValue = (usedBy: FormulaUsedBy): boolean => STORED.has(usedBy);

const STRING_LITERAL = /"(?:[^"\\]|\\.)*"|'(?:[^'\\]|\\.)*'/g;
const PATH = /[A-Za-z][A-Za-z0-9_]*(?:\.[A-Za-z][A-Za-z0-9_]*)+/g;

/** The paths through relationships an expression names, string literals aside. */
export const relatedPaths = (expression: string): readonly string[] => [
  ...new Set(expression.replace(STRING_LITERAL, ' ').match(PATH) ?? []),
];
