// The start chooser (kn-dev spec p8/33 R12-R14): Blank or Generated, else a view template, as a
// radio group with each template's label and description, and what its fill leaves out in words.
// A template the collection cannot fill is disabled, with why.

import { useNavigation } from '@kn/shell-api';
import { useMessages, useT } from '@kn/ui';
import type { ReactNode } from 'react';
import type { Template, TemplateOmission, ViewTemplateFill } from './templates.ts';

export interface PickerOption {
  /** '' for the built-in start (Blank, Generated page). */
  readonly value: string;
  readonly label: string;
  readonly description: string;
  /** The fill over the chosen collection, when there is one. */
  readonly fill?: ViewTemplateFill | undefined;
}

/** A template's label or description: a `setup` message key, else the text itself. */
export function useCopy(): (text: string) => string {
  const t = useT();
  const messages = useMessages();
  return (text) => (Object.hasOwn(messages, text) ? t(text) : text);
}

export function templateOptions(
  templates: readonly Template[],
  copy: (text: string) => string,
  fills: ReadonlyMap<string, ViewTemplateFill>,
): readonly PickerOption[] {
  return templates.map((template) => ({
    value: template.name,
    label: copy(template.label),
    description: template.description === null ? '' : copy(template.description),
    fill: fills.get(template.name),
  }));
}

/** The words for one omission, or null for one an admin need not hear about. */
function omissionText(t: ReturnType<typeof useT>, omission: TemplateOmission): string | null {
  if (omission.reason === 'component') {
    return t('core.templateStart.omitComponent', { component: omission.component ?? '' });
  }
  switch (omission.selector) {
    case 'stageField':
      return t('core.templateStart.omitStage');
    case 'relatedTabs':
      return t('core.templateStart.omitRelated');
    case 'fields.key':
      return t('core.templateStart.omitKey');
    default:
      return null;
  }
}

/** What `fill` leaves out, each once, in words. */
export function Omissions({
  fill,
  collection,
}: {
  readonly fill: ViewTemplateFill | undefined;
  /** The collection's editor, where what is left out is set. */
  readonly collection: { readonly route: string; readonly id: string } | undefined;
}): ReactNode {
  const t = useT();
  const navigation = useNavigation();
  const lines = [
    ...new Set((fill?.omitted ?? []).map((item) => omissionText(t, item)).filter((line) => line !== null)),
  ];
  if (lines.length === 0) {
    return null;
  }
  return (
    <div className="grid gap-1 text-sm text-muted-fg" data-testid="template-omissions">
      <ul className="list-disc pl-5">
        {lines.map((line) => (
          <li key={line}>{line}</li>
        ))}
      </ul>
      {collection === undefined ? null : (
        <a className="underline" href={navigation.href(collection.route, { id: collection.id })}>
          {t('core.templateStart.setFields')}
        </a>
      )}
    </div>
  );
}

export function TemplatePicker({
  name,
  legend,
  options,
  value,
  onChange,
}: {
  readonly name: string;
  readonly legend: string;
  readonly options: readonly PickerOption[];
  readonly value: string;
  readonly onChange: (value: string) => void;
}): ReactNode {
  const t = useT();
  return (
    <fieldset className="grid gap-2">
      <legend className="mb-1 text-sm font-medium">{legend}</legend>
      {options.map((option) => {
        const unavailable = option.fill?.unavailable;
        const reason =
          unavailable === undefined
            ? null
            : unavailable.reason === 'root'
              ? t('core.templateStart.unavailableRoot')
              : t('core.templateStart.unavailableComponent', { component: unavailable.component ?? '' });
        return (
          <label key={option.value} className="flex items-start gap-2 rounded-md border border-border p-2">
            <input
              type="radio"
              name={name}
              value={option.value}
              checked={value === option.value}
              disabled={reason !== null}
              onChange={() => onChange(option.value)}
              data-testid={`template-${option.value === '' ? 'builtin' : option.value}`}
            />
            <span className="grid">
              <span className="text-sm">{option.label}</span>
              {option.description === '' ? null : <span className="text-sm text-muted-fg">{option.description}</span>}
              {reason === null ? null : <span className="text-sm text-muted-fg">{reason}</span>}
            </span>
          </label>
        );
      })}
    </fieldset>
  );
}
