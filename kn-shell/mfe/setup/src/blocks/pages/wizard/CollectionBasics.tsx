// `kn.collection-basics` (spec p2/41, the collection wizard's Basics step): display name, API name
// (derived from the display name until typed), description and active, in the wizard's draft. Its
// client checks make the step invalid; a refused create's messages show at their inputs, and the
// rest above them.
import type { ViewComponentProps } from '@kn/blocks/view-runtime';
import { useCollections } from '@kn/shell-api';
import { Checkbox, ErrorMessage, Field, Input, Label, Textarea, useT } from '@kn/ui';
import { type ReactNode, useEffect, useMemo } from 'react';
import { deriveName } from '../../../core/names.ts';
import { useStepValidity, useWizard } from './context.tsx';
import {
  type Basics,
  COMPOSER_TYPES,
  type ComposerType,
  checkBasics,
  RESERVED_PREFIXES,
  suggestPrefix,
} from './steps.ts';

export function CollectionBasics({ nodeId }: ViewComponentProps): ReactNode {
  const t = useT();
  const wizard = useWizard();
  const draft = wizard?.draft;
  const collections = useCollections('all');
  const used = useMemo(() => {
    const prefixes = new Set(RESERVED_PREFIXES);
    for (const collection of collections.data ?? []) {
      if (collection.idPrefix !== undefined) prefixes.add(collection.idPrefix);
    }
    return prefixes;
  }, [collections.data]);
  const update = wizard?.update;
  // A restored draft or a late collection list can refine an untouched suggestion. A refused
  // create keeps the attempted prefix and its server error until the caller changes the draft.
  useEffect(() => {
    if (draft === undefined || update === undefined || draft.basics.prefixEdited || draft.errors.basics.idPrefix)
      return;
    const idPrefix = suggestPrefix(draft.basics.name, used);
    if (idPrefix !== draft.basics.idPrefix) {
      update((current) =>
        current.basics.name !== draft.basics.name || current.basics.prefixEdited || current.errors.basics.idPrefix
          ? current
          : { ...current, basics: { ...current.basics, idPrefix } },
      );
    }
  }, [draft, update, used]);
  const problems = draft === undefined ? {} : checkBasics(draft.basics, used);
  useStepValidity(nodeId, Object.keys(problems).length === 0);
  if (wizard === null || draft === undefined) {
    return null;
  }
  const { basics, errors, touched } = draft;
  const basicsError = (
    key: 'displayName' | 'name' | 'idPrefix' | 'description' | 'active' | 'composer' | 'inNewMenu',
  ): string | undefined => {
    const own = key === 'displayName' || key === 'name' || key === 'idPrefix' ? problems[key] : undefined;
    return errors.basics[key] ?? (touched && own !== undefined ? t(own) : undefined);
  };
  const composer = basics.composer ?? COMPOSER_TYPES;
  const edit = (change: Partial<Basics>, key: keyof Basics): void =>
    wizard.update((current) => {
      const next = { ...current.basics, ...change };
      if (change.displayName !== undefined && !next.nameEdited) {
        next.name = deriveName(change.displayName);
      }
      const rest: Record<string, string> = { ...current.errors.basics };
      delete rest[key];
      if (next.name !== current.basics.name) {
        delete rest.name;
        if (!next.prefixEdited) {
          next.idPrefix = suggestPrefix(next.name, used);
          delete rest.idPrefix;
        }
      }
      return { ...current, touched: true, basics: next, errors: { ...current.errors, basics: rest } };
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
        <Field
          id="wizard-id-prefix"
          label={t('core.wizard.idPrefix')}
          description={t('core.wizard.idPrefixHint')}
          required
          error={basicsError('idPrefix')}
        >
          {(aria) => (
            <Input
              {...aria}
              testId="wizard-id-prefix-input"
              autoComplete="off"
              value={basics.idPrefix}
              onChange={(event) => edit({ idPrefix: event.target.value, prefixEdited: true }, 'idPrefix')}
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
