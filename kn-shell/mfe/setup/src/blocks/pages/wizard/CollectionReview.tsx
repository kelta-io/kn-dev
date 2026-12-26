// `kn.collection-review` (spec p2/41, the collection wizard's Review step): the draft's basics, the
// profiles given access (when a grant step is in the wizard), the fields, and the display field
// choice: the chosen text field, else the first required one, else the first, else none.
import type { ViewComponentProps } from '@kn/blocks/view-runtime';
import { useFieldTypes } from '@kn/sdk/react';
import { Field, NativeSelect, useT } from '@kn/ui';
import type { ReactNode } from 'react';
import { typeLabel } from '../../../core/fields.ts';
import { ACTIONS, type Action, anyFlag } from '../../../core/profiles/grants.ts';
import { useWizard } from './context.tsx';
import { displayFieldOf, displayFieldOptions } from './steps.ts';

export const ACTION_LABEL: Readonly<Record<Action, string>> = {
  canRead: 'core.profiles.read',
  canCreate: 'core.profiles.create',
  canEdit: 'core.profiles.edit',
  canDelete: 'core.profiles.delete',
};

export function CollectionReview(_props: ViewComponentProps): ReactNode {
  const t = useT();
  const wizard = useWizard();
  const types = useFieldTypes();
  if (wizard === null) {
    return null;
  }
  const { basics, fields, grants } = wizard.draft;
  const displayField = displayFieldOf(wizard.draft.displayField, fields, types.data);
  const textFields = displayFieldOptions(fields, types.data);
  const chosen = Object.entries(grants ?? {}).filter(([, grant]) => anyFlag(grant.flags));
  return (
    <div className="flex flex-col gap-4">
      <dl className="grid max-w-xl grid-cols-[auto_1fr] gap-x-6 gap-y-2 text-sm">
        <dt className="text-muted-fg">{t('core.wizard.displayName')}</dt>
        <dd data-testid="wizard-review-display-name">{basics.displayName}</dd>
        <dt className="text-muted-fg">{t('core.wizard.name')}</dt>
        <dd data-testid="wizard-review-name" className="font-mono">
          {basics.name}
        </dd>
        <dt className="text-muted-fg">{t('core.wizard.idPrefix')}</dt>
        <dd data-testid="wizard-review-id-prefix" className="font-mono">
          {basics.idPrefix}
        </dd>
        <dt className="text-muted-fg">{t('core.wizard.description')}</dt>
        <dd data-testid="wizard-review-description">{basics.description}</dd>
        <dt className="text-muted-fg">{t('core.wizard.status')}</dt>
        <dd data-testid="wizard-review-status">
          {t(basics.active ? 'core.wizard.activeYes' : 'core.wizard.activeNo')}
        </dd>
        {grants === undefined ? null : (
          <>
            <dt className="text-muted-fg">{t('core.wizard.authorization.review')}</dt>
            <dd>
              {chosen.length === 0 ? (
                t('core.wizard.authorization.none')
              ) : (
                <ul data-testid="wizard-review-grants">
                  {chosen.map(([id, grant]) => (
                    <li key={id}>
                      {t('core.wizard.authorization.reviewRow', {
                        profile: grant.name,
                        actions: ACTIONS.filter((action) => grant.flags[action])
                          .map((action) => t(ACTION_LABEL[action]))
                          .join(', '),
                      })}
                    </li>
                  ))}
                </ul>
              )}
            </dd>
          </>
        )}
        <dt className="text-muted-fg">{t('core.wizard.fields')}</dt>
        <dd>
          {fields.length === 0 ? (
            t('core.wizard.noFields')
          ) : (
            <ul data-testid="wizard-review-fields">
              {fields.map((field) => (
                <li key={field.name}>
                  {t('core.wizard.reviewField', {
                    displayName: field.displayName,
                    type: typeLabel(types.data, field.type),
                  })}
                </li>
              ))}
            </ul>
          )}
        </dd>
      </dl>
      <Field
        id="wizard-display-field"
        label={t('core.wizard.displayField')}
        description={t('core.wizard.displayFieldHint')}
        className="max-w-xl"
      >
        {(aria) => (
          <NativeSelect
            {...aria}
            testId="wizard-display-field-select"
            disabled={textFields.length === 0}
            value={displayField}
            onChange={(event) => {
              const value = event.target.value;
              wizard.update((d) => ({ ...d, displayField: value }));
            }}
          >
            {textFields.length === 0 ? <option value="">{t('core.wizard.displayFieldNone')}</option> : null}
            {textFields.map((field) => (
              <option key={field.name} value={field.name}>
                {field.displayName}
              </option>
            ))}
          </NativeSelect>
        )}
      </Field>
    </div>
  );
}
