// The plan rendering of the packages page (kn-dev spec p2/36 R23), shared with the sandboxes page's
// refresh (kn-dev spec p6/03 → The setup page): destructive steps, the tenant's kept changes and the
// other steps apart, then the blocked and unwritable items. `prefix` names the test ids, so each page
// keeps its own; `children` adds a page's own sections under the steps.
import { Badge, Section, useT } from '@kn/ui';
import type { ReactNode } from 'react';
import type { PackagePlan, PlanStep } from './model.ts';

function StepList({ steps, testId }: { readonly steps: readonly PlanStep[]; readonly testId: string }): ReactNode {
  return (
    <ul data-testid={testId} className="flex flex-col gap-1 text-sm">
      {steps.map((step) => (
        <li key={`${step.type} ${step.key}`} data-testid={`${testId}-${step.type}-${step.key}`}>
          <Badge tone={step.destructive ? 'danger' : 'neutral'}>{step.action}</Badge> {step.type} {step.key}
        </li>
      ))}
    </ul>
  );
}

export interface PlanViewProps {
  readonly plan: PackagePlan;
  /** The test ids' prefix: `<prefix>-plan`, `<prefix>-destructive`, … */
  readonly prefix: string;
  /** What an empty plan says on this page. */
  readonly emptyMessage: string;
  readonly children?: ReactNode;
}

export function PlanView({ plan, prefix, emptyMessage, children }: PlanViewProps): ReactNode {
  const t = useT();
  return (
    <div data-testid={`${prefix}-plan`} className="flex flex-col gap-4">
      {plan.bundle === null ? null : (
        <p data-testid={`${prefix}-plan-bundle`} className="text-sm">
          {t('core.packages.planBundle', {
            name: plan.bundle.name,
            version: plan.bundle.version,
            installed: plan.bundle.installedVersion ?? t('core.packages.notInstalled'),
          })}{' '}
          {t('core.packages.planSeed', {
            create: plan.bundle.seed.create,
            keep: plan.bundle.seed.keep,
            keepDeleted: plan.bundle.seed.keepDeleted,
          })}
        </p>
      )}
      {plan.empty ? <p data-testid={`${prefix}-plan-empty`}>{emptyMessage}</p> : null}
      {plan.destructive.length === 0 ? null : (
        <Section title={t('core.packages.destructive')}>
          <StepList steps={plan.destructive} testId={`${prefix}-destructive`} />
        </Section>
      )}
      {plan.conflicts.length === 0 ? null : (
        <Section title={t('core.packages.conflicts')}>
          <StepList steps={plan.conflicts} testId={`${prefix}-conflicts`} />
        </Section>
      )}
      {plan.steps.length === 0 ? null : (
        <Section title={t('core.packages.steps')}>
          <StepList steps={plan.steps} testId={`${prefix}-steps`} />
        </Section>
      )}
      {[...plan.blocked, ...plan.unwritable].length === 0 ? null : (
        <ul data-testid={`${prefix}-blocked`} className="flex flex-col gap-1 text-danger text-sm">
          {plan.blocked.map((ref) => (
            <li key={`b ${ref}`}>{t('core.packages.blockedItem', { item: ref })}</li>
          ))}
          {plan.unwritable.map((ref) => (
            <li key={`u ${ref}`}>{t('core.packages.unwritableItem', { item: ref })}</li>
          ))}
        </ul>
      )}
      {children}
    </div>
  );
}
