/**
 * What a write prints (kn-dev spec p5/20 C16, C20). Text: the plan, one line per step, then
 * `applied: <counts per action>`, `unchanged` or `planned`. `--output json`: one document
 * `{outcome, plan, apply}`. A change's `before` and `after` are printed only with
 * `--show-values`: an item may hold a value its author would not put in a log.
 */
import type { Result } from '../../command.ts';

export interface Reference {
  type: string;
  key: string;
}

export interface Change {
  pointer: string;
  before?: unknown;
  after?: unknown;
}

export interface Step {
  action: string;
  type: string;
  key: string;
  destructive?: boolean;
  blocked?: boolean;
  blockedBy?: unknown;
  cascade?: Reference[];
  changes?: Change[];
  [member: string]: unknown;
}

export interface Plan {
  digest: string;
  empty: boolean;
  destructive?: boolean;
  blocked?: boolean;
  touchesAdministrators?: boolean;
  steps: Step[];
  [member: string]: unknown;
}

export type Outcome = 'applied' | 'unchanged' | 'planned';

export function isBlocked(plan: Plan): boolean {
  return plan.blocked === true || plan.steps.some((step) => step.blocked === true);
}

export function stepLine(step: Step): string {
  const marks = [step.destructive === true ? 'destructive' : '', step.blocked === true ? 'blocked' : ''].filter(
    (mark) => mark !== '',
  );
  const cascade = step.cascade ?? [];
  return [
    `${step.action} ${step.type} ${step.key}`,
    ...marks,
    ...(cascade.length > 0 ? [`cascade: ${cascade.map((c) => `${c.type} ${c.key}`).join(', ')}`] : []),
  ].join('  ');
}

export function planText(plan: Plan, showValues: boolean): string {
  if (plan.empty || plan.steps.length === 0) return 'No changes.';
  const lines: string[] = [];
  for (const step of plan.steps) {
    lines.push(stepLine(step));
    if (!showValues) continue;
    for (const change of step.changes ?? []) {
      const before = 'before' in change ? JSON.stringify(change.before) : '(none)';
      const after = 'after' in change ? JSON.stringify(change.after) : '(none)';
      lines.push(`    ${change.pointer}: ${before} => ${after}`);
    }
  }
  return lines.join('\n');
}

/** The plan without change values, unless `--show-values`. */
export function shownPlan(plan: Plan, showValues: boolean): Plan {
  if (showValues) return plan;
  return {
    ...plan,
    steps: plan.steps.map((step) => ({
      ...step,
      changes: (step.changes ?? []).map((change) => ({ pointer: change.pointer })),
    })),
  };
}

export function counts(plan: Plan): string {
  const byAction = new Map<string, number>();
  for (const step of plan.steps) byAction.set(step.action, (byAction.get(step.action) ?? 0) + 1);
  return [...byAction.entries()].map(([action, n]) => `${action} ${n}`).join(', ');
}

export function writeResult(outcome: Outcome, plan: Plan, apply: unknown, showValues: boolean): Result {
  const tail = outcome === 'applied' ? `applied: ${counts(plan)}` : outcome;
  return {
    data: { outcome, plan: shownPlan(plan, showValues), apply: apply ?? null },
    text: plan.empty ? tail : `${planText(plan, showValues)}\n${tail}`,
  };
}
