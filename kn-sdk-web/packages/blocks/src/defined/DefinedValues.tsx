import type { RenderModelDefinedValues } from '@kn/protocol';
import { Checkbox, ErrorMessage, Input, Label, NativeSelect, Switch, Textarea, useT } from '@kn/ui';
import { type ReactNode, useId } from 'react';
import { formatDate, formatDateTime, formatNumber } from '../FieldValue.tsx';
import type { ViewComponentProps } from '../view-runtime/registry.tsx';

type Ready = Extract<RenderModelDefinedValues, { status: 'ready' }>;
type Item = Ready['groups'][number]['items'][number];

/**
 * `kn.defined-values` (kn-dev spec p10/11 R36): the items of a resolved set as the controls their
 * types use. The core decides what shows, in which order and what is wrong; every edit is
 * `change {key, value}` and the core writes the whole values object to the node's state entry.
 */
export function DefinedValuesNode(node: ViewComponentProps<RenderModelDefinedValues>): ReactNode {
  return node.model === undefined ? null : <DefinedValuesControl model={node.model} dispatch={node.dispatch} />;
}

export function DefinedValuesControl({
  model,
  dispatch,
}: {
  readonly model: RenderModelDefinedValues;
  readonly dispatch: ViewComponentProps<RenderModelDefinedValues>['dispatch'];
}): ReactNode {
  if (model.status === 'invalid') return <ErrorMessage testId="kn-defined-values" title={model.errorText} />;
  if (model.status === 'noSet') {
    return (
      <p data-testid="kn-defined-values" data-state="no-set" className="text-muted-fg text-sm">
        {model.text}
      </p>
    );
  }
  return <DefinedValuesReady model={model} dispatch={dispatch} />;
}

function DefinedValuesReady({
  model,
  dispatch,
}: {
  readonly model: Ready;
  readonly dispatch: ViewComponentProps<RenderModelDefinedValues>['dispatch'];
}): ReactNode {
  return (
    <div
      data-testid="kn-defined-values"
      data-set={model.set ?? ''}
      className="flex min-w-0 flex-col gap-4"
      {...(model.label === '' ? {} : { role: 'group', 'aria-label': model.label })}
    >
      {model.groups.map((group) => (
        <fieldset
          key={group.label ?? ''}
          data-testid="kn-defined-values-group"
          data-group={group.label ?? ''}
          className="m-0 flex min-w-0 flex-col gap-3 border-0 p-0"
        >
          {group.label === null ? null : <legend className="font-medium text-sm">{group.label}</legend>}
          {model.readOnly ? (
            <dl className="flex min-w-0 flex-col gap-2">
              {group.items.map((item) => (
                <ItemValue key={item.key} item={item} />
              ))}
            </dl>
          ) : (
            group.items.map((item) => (
              <ItemControl
                key={item.key}
                item={item}
                disabled={model.disabled}
                onChange={(value) => dispatch('change', { key: item.key, value })}
              />
            ))
          )}
        </fieldset>
      ))}
    </div>
  );
}

function ItemValue({ item }: { readonly item: Item }): ReactNode {
  const t = useT();
  const value = item.value;
  const label = (key: unknown) => item.options.find((option) => option.value === key)?.label ?? String(key);
  let shown: string;
  if (value === null || value === '' || (Array.isArray(value) && value.length === 0)) {
    shown = t('blocks.value.empty');
  } else {
    switch (item.control) {
      case 'select':
        shown = label(value);
        break;
      case 'multiselect':
        shown = Array.isArray(value) ? value.map(label).join(', ') : label(value);
        break;
      case 'toggle':
        shown = t(value === true ? 'blocks.value.yes' : 'blocks.value.no');
        break;
      case 'date':
        shown = formatDate(value);
        break;
      case 'datetime':
        shown = formatDateTime(value);
        break;
      case 'integer':
      case 'number':
        shown = formatNumber(value);
        break;
      default:
        shown = String(value);
    }
  }
  return (
    <div data-testid="kn-defined-values-item" data-key={item.key}>
      <dt className="text-muted-fg text-sm">{item.label}</dt>
      <dd>{item.displayText ?? shown}</dd>
    </div>
  );
}

function ItemControl({
  item,
  disabled,
  onChange,
}: {
  readonly item: Item;
  readonly disabled: boolean;
  readonly onChange: (value: unknown) => void;
}): ReactNode {
  const id = useId();
  const described = [item.help ? `${id}-help` : null, item.error ? `${id}-error` : null].filter(Boolean).join(' ');
  const aria = {
    id,
    disabled,
    'data-testid': 'kn-defined-values-control',
    ...(described === '' ? {} : { 'aria-describedby': described }),
    ...(item.error ? { 'aria-invalid': true } : {}),
  } as const;
  const text = typeof item.value === 'string' || typeof item.value === 'number' ? String(item.value) : '';
  const picked = Array.isArray(item.value) ? (item.value as string[]) : [];
  let control: ReactNode;
  switch (item.control) {
    case 'textarea':
      control = <Textarea {...aria} value={text} onChange={(e) => onChange(e.target.value)} />;
      break;
    case 'integer':
    case 'number':
      control = (
        <Input
          {...aria}
          type="number"
          inputMode={item.control === 'integer' ? 'numeric' : 'decimal'}
          step={item.control === 'integer' ? 1 : 'any'}
          value={text}
          onChange={(e) => onChange(e.target.value === '' ? null : Number(e.target.value))}
        />
      );
      break;
    case 'toggle':
      control = (
        <Switch
          id={id}
          testId="kn-defined-values-control"
          checked={item.value === true}
          disabled={disabled}
          {...(described === '' ? {} : { 'aria-describedby': described })}
          onCheckedChange={(checked) => onChange(checked === true)}
        />
      );
      break;
    case 'date':
      control = <Input {...aria} type="date" value={text} onChange={(e) => onChange(e.target.value)} />;
      break;
    case 'datetime':
      control = <Input {...aria} type="datetime-local" value={text} onChange={(e) => onChange(e.target.value)} />;
      break;
    case 'select':
      control = (
        <NativeSelect {...aria} value={text} onChange={(e) => onChange(e.target.value)}>
          <option value="" />
          {item.options.map((option) => (
            <option key={option.value} value={option.value}>
              {option.label}
            </option>
          ))}
        </NativeSelect>
      );
      break;
    case 'multiselect':
      control = (
        <fieldset aria-labelledby={`${id}-label`} className="m-0 flex min-w-0 flex-col gap-1 border-0 p-0">
          {item.options.map((option, index) => (
            <div key={option.value} className="flex items-center gap-2 text-sm">
              <Checkbox
                id={`${id}-option-${index}`}
                checked={picked.includes(option.value)}
                disabled={disabled}
                testId="kn-defined-values-control"
                onCheckedChange={(checked) =>
                  onChange(
                    checked === true ? [...picked, option.value] : picked.filter((value) => value !== option.value),
                  )
                }
              />
              <Label htmlFor={`${id}-option-${index}`} className="font-normal">
                {option.label}
              </Label>
            </div>
          ))}
        </fieldset>
      );
      break;
    default:
      control = <Input {...aria} type="text" value={text} onChange={(e) => onChange(e.target.value)} />;
  }
  return (
    <div data-testid="kn-defined-values-item" data-key={item.key} className="flex flex-col gap-1">
      <Label id={`${id}-label`} htmlFor={id} required={item.required}>
        {item.label}
      </Label>
      {control}
      {item.help ? (
        <p id={`${id}-help`} className="text-muted-fg text-xs">
          {item.help}
        </p>
      ) : null}
      {item.error ? (
        <p id={`${id}-error`} role="alert" className="text-danger text-xs">
          {item.error}
        </p>
      ) : null}
    </div>
  );
}
