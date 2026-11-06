export const COHORT_SLICES: readonly string[];
export const COHORT_NAME: string;
export interface OperationScope {
  kind: "milestone-operation-scope";
  name: string;
  manifestSha256: string;
  operationsSha256: string;
  slices: readonly string[];
}
export function operationOwner(op: { method: string; path: string }): string;
export function validateOperationScope(
  scope: unknown,
  manifestSha256: string,
  operationsSha256: string,
): OperationScope;
export function projectOperations<T extends { method: string; path: string }>(
  operations: readonly T[],
  scope?: OperationScope,
): readonly T[];
