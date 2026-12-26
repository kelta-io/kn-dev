// `kn.collection-wizard` and `kn.collection-wizard-step` (spec p2/41, were the collection wizard page; spec p1/11 →
// Collection wizard, R18, C9). The wizard holds the draft in block context (`context.tsx`) and the
// host's draft port (`useNodeDraft`), so a close keeps what was typed; its `steps` slot holds
// `kn.collection-wizard-step`s, each a `title` and one slot. A step whose `requiresCreate` collection the caller
// cannot create is left out (the Authorization step, kn-dev spec p2/04 R15). Next is disabled only by
// the current step's client checks; the last step runs the `submit` action. A refused create goes
// back to the first step with each message at its input or field row, and never disables Next
// (finding 16). Route names come from props: `cancelRoute`, `doneRoute` (opened with `{id}`), and
// `relatedRoute` (a profile whose grant failed, with `{id}`).
import { RouteLink } from '@kn/blocks';
import { useNodeDraft, type ViewComponentProps } from '@kn/blocks/view-runtime';
import { useApi, useFieldTypes } from '@kn/sdk/react';
import { useNavigation, usePermissions } from '@kn/shell-api';
import { Button, buttonVariants, Section, Stepper, useT } from '@kn/ui';
import { type ReactNode, useCallback, useContext, useLayoutEffect, useMemo, useRef, useState } from 'react';
import { routeOf, text } from '../props.ts';
import { SUBMIT_ACTIONS } from './actions.ts';
import { type CollectionDraft, draftOf, StepContext, WizardContext, type WizardValue } from './context.tsx';

interface Step {
  readonly id: string;
  readonly title: string;
}

interface Created {
  readonly id: string;
  readonly failed: readonly { readonly id: string; readonly name: string }[];
}

export function Wizard({ props, slots, nodeId }: ViewComponentProps): ReactNode {
  const t = useT();
  const form = useNodeDraft(nodeId);
  const client = useApi();
  const types = useFieldTypes();
  const navigation = useNavigation();
  const cancelRoute = routeOf(props.cancelRoute);
  const doneRoute = routeOf(props.doneRoute);
  const relatedRoute = routeOf(props.relatedRoute);
  const submit = SUBMIT_ACTIONS[text(props.submit) ?? ''];
  const [draft, setDraft] = useState<CollectionDraft>(() => draftOf(form.draft?.collection));
  const [steps, setSteps] = useState<readonly Step[]>([]);
  const [index, setIndex] = useState(() => (typeof form.draft?.step === 'number' ? form.draft.step : 0));
  const [validity, setValidity] = useState<Readonly<Record<string, Readonly<Record<string, boolean>>>>>({});
  const [busy, setBusy] = useState(false);
  const [created, setCreated] = useState<Created | null>(null);
  const onDraft = form.onDraft;
  const kept = useRef({ draft, index });
  kept.current = { draft, index };

  const keep = useCallback((next: CollectionDraft, step: number) => onDraft?.({ collection: next, step }), [onDraft]);
  const update = useCallback(
    (change: (current: CollectionDraft) => CollectionDraft) => {
      setDraft((current) => {
        const next = change(current);
        keep(next, kept.current.index);
        return next;
      });
    },
    [keep],
  );
  const register = useCallback((id: string, title: string) => {
    setSteps((current) =>
      current.some((step) => step.id === id)
        ? current.map((step) => (step.id === id ? { id, title } : step))
        : [...current, { id, title }],
    );
    return () => setSteps((current) => current.filter((step) => step.id !== id));
  }, []);
  const report = useCallback((step: string, child: string, valid: boolean) => {
    setValidity((current) =>
      current[step]?.[child] === valid ? current : { ...current, [step]: { ...current[step], [child]: valid } },
    );
  }, []);

  const last = Math.max(steps.length - 1, 0);
  const at = Math.min(index, last);
  const current = steps[at]?.id;
  const value = useMemo<WizardValue>(
    () => ({ draft, update, register, current, report }),
    [draft, update, register, current, report],
  );
  const valid = current === undefined || Object.values(validity[current] ?? {}).every(Boolean);

  const go = (step: number): void => {
    setIndex(step);
    keep(kept.current.draft, step);
  };
  const next = (): void => {
    update((d) => ({ ...d, touched: true }));
    if (valid) {
      go(Math.min(at + 1, last));
    }
  };
  const create = async (): Promise<void> => {
    if (submit === undefined) {
      return;
    }
    // A restored draft or a refreshed available-prefix list can invalidate an earlier step.
    const invalid = steps.findIndex((step) => !Object.values(validity[step.id] ?? {}).every(Boolean));
    if (invalid !== -1) {
      update((d) => ({ ...d, touched: true }));
      go(invalid);
      return;
    }
    setBusy(true);
    try {
      const outcome = await submit.run(draft, { client, types: types.data, fallback: t('core.wizard.failed') });
      if (outcome.kind === 'refused') {
        update((d) => ({ ...d, errors: outcome.errors }));
        go(0);
      } else if (outcome.kind === 'partial') {
        setCreated({ id: outcome.id, failed: outcome.failed });
      } else if (doneRoute !== undefined) {
        navigation.navigate(doneRoute, { id: outcome.id });
      }
    } finally {
      setBusy(false);
    }
  };

  return (
    <WizardContext.Provider value={value}>
      <div data-testid="collection-wizard-page" className="flex flex-col gap-4">
        <Stepper
          testId="wizard-step-indicator"
          circleTestIdPrefix="wizard-step-circle-"
          current={at + 1}
          steps={steps.map((step) => ({ label: step.title }))}
        />
        {created === null ? null : (
          <Section title={t('core.wizard.authorization')}>
            <div role="alert" data-testid="wizard-grant-failures" className="flex flex-col gap-2 text-sm">
              <p>{t('core.wizard.authorization.failed')}</p>
              <ul className="list-disc pl-5">
                {created.failed.map((profile) => (
                  <li key={profile.id}>
                    {relatedRoute === undefined ? (
                      profile.name
                    ) : (
                      <RouteLink route={relatedRoute} params={{ id: profile.id }}>
                        {profile.name}
                      </RouteLink>
                    )}
                  </li>
                ))}
              </ul>
              {doneRoute === undefined ? null : (
                <div>
                  <RouteLink
                    route={doneRoute}
                    params={{ id: created.id }}
                    className={buttonVariants({ variant: 'secondary' })}
                  >
                    {t('core.wizard.authorization.open')}
                  </RouteLink>
                </div>
              )}
            </div>
          </Section>
        )}
        {slots.steps}
        <div className="flex flex-wrap justify-between gap-2">
          <Button
            variant="ghost"
            testId="wizard-cancel-button"
            onClick={() => (cancelRoute === undefined ? undefined : navigation.navigate(cancelRoute))}
          >
            {t('core.wizard.cancel')}
          </Button>
          <div className="flex gap-2">
            {at === 0 ? null : (
              <Button variant="secondary" testId="wizard-back-button" onClick={() => go(at - 1)}>
                {t('core.wizard.back')}
              </Button>
            )}
            {at === last ? (
              <Button
                testId="wizard-create-button"
                disabled={busy || created !== null || submit === undefined}
                aria-busy={busy || undefined}
                onClick={() => void create()}
              >
                {t('core.wizard.create')}
              </Button>
            ) : (
              <Button testId="wizard-next-button" disabled={!valid} onClick={next}>
                {t('core.wizard.next')}
              </Button>
            )}
          </div>
        </div>
      </div>
    </WizardContext.Provider>
  );
}

/** One step: its `title` in the stepper and as its heading, and its slot, shown while current. */
export function WizardStep({ nodeId, props, slots }: ViewComponentProps): ReactNode {
  const wizard = useContext(WizardContext);
  const permissions = usePermissions();
  const title = text(props.title) ?? '';
  const requires = text(props.requiresCreate);
  const available = requires === null || permissions.objectPermissions[requires]?.canCreate !== false;
  const register = wizard?.register;
  useLayoutEffect(
    () => (available && register !== undefined ? register(nodeId, title) : undefined),
    [available, register, nodeId, title],
  );
  if (wizard === null || !available) {
    return null;
  }
  return (
    <StepContext.Provider value={nodeId}>
      <div hidden={wizard.current !== nodeId}>
        <Section title={title}>{slots.children}</Section>
      </div>
    </StepContext.Provider>
  );
}
