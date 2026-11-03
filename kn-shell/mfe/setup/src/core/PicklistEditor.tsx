import type { PicklistOptions } from '@kn/sdk';
import { Button, Checkbox, Field, Input, Label, NativeSelect, useT } from '@kn/ui';
import type { ReactNode } from 'react';

interface Props {
  readonly value: PicklistOptions;
  readonly onChange: (value: PicklistOptions) => void;
}
/** Field-owned rows or a shared source. Existing dependency mappings survive source/label edits. */
export function PicklistEditor({ value, onChange }: Props): ReactNode {
  const t = useT();
  const shared = value.global !== undefined;
  const options = value.values ?? [];
  const dependency = value.dependency === undefined ? {} : { dependency: value.dependency };
  const update = (index: number, key: 'value' | 'label' | 'color', text: string): void => {
    onChange({
      ...value,
      values: options.map((option, i) => {
        if (i !== index) return option;
        const next = { ...option, [key]: text };
        if (key !== 'value' && text === '') delete next[key];
        return next;
      }),
    });
  };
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
          {options.map((option, index) => (
            <div key={`${index}`} className="grid grid-cols-2 gap-2 rounded border border-line p-2">
              <Field id={`picklist-${index}-value`} label={t('core.picklist.value')}>
                {(aria) => (
                  <Input
                    {...aria}
                    value={option.value}
                    onChange={(event) => update(index, 'value', event.target.value)}
                  />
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
              <div className="flex items-center gap-2">
                <Checkbox
                  id={`picklist-${index}-active`}
                  checked={option.active !== false}
                  onCheckedChange={(active) =>
                    onChange({
                      ...value,
                      values: options.map((row, i) => (i === index ? { ...row, active: active === true } : row)),
                    })
                  }
                />
                <Label htmlFor={`picklist-${index}-active`}>{t('core.picklist.active')}</Label>
                <Button
                  type="button"
                  variant="secondary"
                  onClick={() => onChange({ ...value, values: options.filter((_, i) => i !== index) })}
                  aria-label={t('core.picklist.remove', { value: option.label || option.value || String(index + 1) })}
                >
                  {t('core.picklist.removeButton')}
                </Button>
              </div>
            </div>
          ))}
          <Button
            type="button"
            variant="secondary"
            onClick={() => onChange({ ...value, values: [...options, { value: '' }] })}
          >
            {t('core.picklist.add')}
          </Button>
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
