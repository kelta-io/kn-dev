/** The functions the formula editor offers (kn-dev spec p8/40 R21): kn-protocol `ui/formula-functions.json`. */
import catalog from './functions.json' with { type: 'json' };
import type { FormulaSurface } from './surfaces.ts';

export interface FunctionArgument {
  readonly name: string;
  readonly type: string;
  readonly optional?: boolean | undefined;
  readonly repeats?: boolean | undefined;
}

export interface FormulaFunction {
  readonly name: string;
  readonly category: string;
  readonly arguments: readonly FunctionArgument[];
  readonly returns: string;
  /** The message of its one line of help. */
  readonly messageKey: string;
  /** The surfaces that run it; absent: every one. */
  readonly availableOn?: readonly string[] | undefined;
}

export const FORMULA_FUNCTIONS: readonly FormulaFunction[] = catalog.functions;

export const functionsFor = (usedBy: FormulaSurface): readonly FormulaFunction[] =>
  FORMULA_FUNCTIONS.filter((entry) => entry.availableOn?.includes(usedBy) !== false);

/** `IF(condition, then, else)`; an optional argument in brackets, a repeated one with an ellipsis. */
export function signatureOf(entry: FormulaFunction): string {
  const parts = entry.arguments.map((argument) => {
    const name = argument.repeats === true ? `${argument.name}, …` : argument.name;
    return argument.optional === true ? `[${name}]` : name;
  });
  return `${entry.name}(${parts.join(', ')})`;
}
