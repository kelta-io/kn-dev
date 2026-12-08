import { AddCountriesButton, IconPicker } from '@kn/blocks';
import type { PicklistOptions } from '@kn/sdk';
import { Button, Checkbox, Field, Input, Label, NativeSelect, useT } from '@kn/ui';
import type { ReactNode } from 'react';

interface Props {
  readonly value: PicklistOptions;
  readonly onChange: (value: PicklistOptions) => void;
}
/**
 * Field-owned rows or a shared source. Existing dependency mappings survive source/label edits. A
 * row's icon is the icon picker's (kn-dev spec p8/14 R11); Add countries fills the rows from
 * kn-protocol's country list, merged by value (R28).
 */
export function PicklistEditor({ value, onChange }: Props): ReactNode {
  const t = useT();
  const shared = value.global !== undefined;
  const options = value.values ?? [];
  const dependency = value.dependency === undefined ? {} : { dependency: value.dependency };
  return (
    <div className="flex flex-col gap-3">
      <Field id="field-dialog-picklist-source" label={t('core.picklist.source')}>
        {(aria) => (
          <NativeSelect
            {...aria}
            value={shared ? 'global' : 'local'}
            onChange={(event) =>
              onChange(
                event.target.value === 'global'
                  ? { global: '', ...dependency }
                  : { values: [], restricted: true, ...dependency },
              )
            }
          >
            <option value="local">{t('core.picklist.local')}</option>
            <option value="global">{t('core.picklist.global')}</option>
          </NativeSelect>
        )}
      </Field>
      {shared ? (
        <Field id="field-dialog-picklist-global" label={t('core.picklist.globalName')}>
          {(aria) => (
            <Input
              {...aria}
              value={value.global ?? ''}
              onChange={(event) => onChange({ ...value, global: event.target.value })}
            />
          )}
        </Field>
      ) : (
        <>
          <PicklistRows values={options} onChange={(values) => onChange({ ...value, values })} />
          <div className="flex items-center gap-2">
            <Checkbox
              id="field-dialog-picklist-restricted"
              checked={value.restricted !== false}
              onCheckedChange={(restricted) => onChange({ ...value, restricted: restricted === true })}
            />
            <Label htmlFor="field-dialog-picklist-restricted">{t('core.picklist.restricted')}</Label>
          </div>
        </>
      )}
    </div>
  );
}

type Option = NonNullable<PicklistOptions['values']>[number];

/**
 * A picklist's rows: value, label, color, the icon picker (kn-dev spec p8/14 R11), active and
 * remove, then Add and Add countries (R28: kn-protocol's country list, merged by value). Shared by
 * a field's own values and a global picklist's (`core.global-picklists.values`).
 */
export function PicklistRows({
  values: options,
  onChange,
}: {
  readonly values: readonly Option[];
  readonly onChange: (values: Option[]) => void;
}): ReactNode {
  const t = useT();
  const update = (index: number, key: 'value' | 'label' | 'color' | 'icon', text: string): void => {
    onChange(
      options.map((option, i) => {
        if (i !== index) return option;
        const next = { ...option, [key]: text };
        if (key !== 'value' && text === '') delete next[key];
        return next;
      }),
    );
  };
  return (
    <>
      {options.map((option, index) => (
        <div key={`${index}`} className="grid grid-cols-2 gap-2 rounded border border-line p-2">
          <Field id={`picklist-${index}-value`} label={t('core.picklist.value')}>
            {(aria) => (
              <Input {...aria} value={option.value} onChange={(event) => update(index, 'value', event.target.value)} />
            )}
          </Field>
          <Field id={`picklist-${index}-label`} label={t('core.picklist.label')}>
            {(aria) => (
              <Input
                {...aria}
                value={option.label ?? ''}
                placeholder={option.value}
                onChange={(event) => update(index, 'label', event.target.value)}
              />
            )}
          </Field>
          <Field id={`picklist-${index}-color`} label={t('core.picklist.color')}>
            {(aria) => (
              <Input
                {...aria}
                value={option.color ?? ''}
                onChange={(event) => update(index, 'color', event.target.value)}
              />
            )}
          </Field>
          <Field id={`picklist-${index}-icon`} label={t('core.picklist.icon')}>
            {(aria) => (
              <IconPicker
                {...aria}
                value={option.icon ?? null}
                testId={`picklist-${index}-icon`}
                onChange={(icon) => update(index, 'icon', icon ?? '')}
              />
            )}
          </Field>
          <div className="flex items-center gap-2">
            <Checkbox
              id={`picklist-${index}-active`}
              checked={option.active !== false}
              onCheckedChange={(active) =>
                onChange(options.map((row, i) => (i === index ? { ...row, active: active === true } : row)))
              }
            />
            <Label htmlFor={`picklist-${index}-active`}>{t('core.picklist.active')}</Label>
            <Button
              type="button"
              variant="secondary"
              onClick={() => onChange(options.filter((_, i) => i !== index))}
              aria-label={t('core.picklist.remove', { value: option.label || option.value || String(index + 1) })}
            >
              {t('core.picklist.removeButton')}
            </Button>
          </div>
        </div>
      ))}
      <div className="flex flex-wrap items-start gap-2">
        <Button type="button" variant="secondary" onClick={() => onChange([...options, { value: '' }])}>
          {t('core.picklist.add')}
        </Button>
        <AddCountriesButton values={options} onChange={onChange} />
      </div>
    </>
  );
}
