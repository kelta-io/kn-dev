// `kn.collection-basics` (spec p2/41, the collection wizard's Basics step): display name, API name
// (derived from the display name until typed), description and active, in the wizard's draft. Its
// client checks make the step invalid; a refused create's messages show at their inputs, and the
// rest above them.
import type { ViewComponentProps } from '@kn/blocks/view-runtime';
import { Checkbox, ErrorMessage, Field, Input, Label, Textarea, useT } from '@kn/ui';
import type { ReactNode } from 'react';
import { useStepValidity, useWizard } from './context.tsx';
import { type Basics, COMPOSER_TYPES, type ComposerType, checkBasics, deriveName } from './steps.ts';

export function CollectionBasics({ nodeId }: ViewComponentProps): ReactNode {
  const t = useT();
  const wizard = useWizard();
  const draft = wizard?.draft;
  const problems = draft === undefined ? {} : checkBasics(draft.basics);
  useStepValidity(nodeId, Object.keys(problems).length === 0);
  if (wizard === null || draft === undefined) {
    return null;
  }
  const { basics, errors, touched } = draft;
  const basicsError = (
    key: 'displayName' | 'name' | 'description' | 'active' | 'composer' | 'inNewMenu',
  ): string | undefined => {
    const own = key === 'displayName' || key === 'name' ? problems[key] : undefined;
    return errors.basics[key] ?? (touched && own !== undefined ? t(own) : undefined);
  };
  const composer = basics.composer ?? COMPOSER_TYPES;
  const edit = (change: Partial<Basics>, key: keyof Basics): void =>
    wizard.update((current) => {
      const next = { ...current.basics, ...change };
      const { [key]: _cleared, ...rest } = current.errors.basics;
      return {
        ...current,
        touched: true,
        basics:
          change.displayName !== undefined && !next.nameEdited
            ? { ...next, name: deriveName(change.displayName) }
            : next,
        errors: { ...current.errors, basics: rest },
      };
    });
  return (
    <div className="flex flex-col gap-4">
      {errors.summary.length === 0 ? null : (
        <ErrorMessage title={t('core.wizard.failed')} detail={errors.summary.join(' ')} />
      )}
      {Object.keys(errors.rows).length === 0 ? null : (
        <p role="alert" className="text-danger text-sm">
          {t('core.wizard.fieldErrors')}
        </p>
      )}
      <div className="flex max-w-xl flex-col gap-4">
        <Field
          id="wizard-display-name"
          label={t('core.wizard.displayName')}
          required
          error={basicsError('displayName')}
        >
          {(aria) => (
            <Input
              {...aria}
              testId="wizard-display-name-input"
              autoComplete="off"
              value={basics.displayName}
              onChange={(event) => edit({ displayName: event.target.value }, 'displayName')}
            />
          )}
        </Field>
        <Field
          id="wizard-name"
          label={t('core.wizard.name')}
          description={t('core.wizard.nameHint')}
          required
          error={basicsError('name')}
        >
          {(aria) => (
            <Input
              {...aria}
              testId="wizard-name-input"
              autoComplete="off"
              value={basics.name}
              onChange={(event) => edit({ name: event.target.value, nameEdited: true }, 'name')}
            />
          )}
        </Field>
        <Field id="wizard-description" label={t('core.wizard.description')} error={basicsError('description')}>
          {(aria) => (
            <Textarea
              {...aria}
              testId="wizard-description-input"
              value={basics.description}
              onChange={(event) => edit({ description: event.target.value }, 'description')}
            />
          )}
        </Field>
        <div className="flex items-center gap-2">
          <Checkbox
            id="wizard-active"
            testId="wizard-active-checkbox"
            checked={basics.active}
            onCheckedChange={(checked) => edit({ active: checked === true }, 'active')}
          />
          <Label htmlFor="wizard-active">{t('core.wizard.active')}</Label>
        </div>
        <div className="flex items-center gap-2">
          <Checkbox
            id="wizard-in-new-menu"
            testId="wizard-in-new-menu-checkbox"
            checked={basics.inNewMenu ?? true}
            onCheckedChange={(checked) => edit({ inNewMenu: checked === true }, 'inNewMenu')}
          />
          <Label htmlFor="wizard-in-new-menu">{t('core.wizard.inNewMenu')}</Label>
        </div>
        <fieldset className="m-0 flex flex-col gap-2 border-0 p-0">
          <legend className="font-medium text-sm">{t('core.wizard.composer')}</legend>
          {COMPOSER_TYPES.map((type: ComposerType) => (
            <div key={type} className="flex items-center gap-2">
              <Checkbox
                id={`wizard-composer-${type}`}
                testId={`wizard-composer-${type}-checkbox`}
                checked={composer.includes(type)}
                onCheckedChange={(checked) =>
                  edit(
                    {
                      composer: COMPOSER_TYPES.filter((each) =>
                        each === type ? checked === true : composer.includes(each),
                      ),
                    },
                    'composer',
                  )
                }
              />
              <Label htmlFor={`wizard-composer-${type}`}>{t(`core.wizard.composer.${type}`)}</Label>
            </div>
          ))}
          {basicsError('composer') === undefined ? null : (
            <p role="alert" className="m-0 text-danger text-sm">
              {basicsError('composer')}
            </p>
          )}
        </fieldset>
      </div>
    </div>
  );
}
