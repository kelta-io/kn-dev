// The binding editor (spec p2/35 R6, amended by p2/41 X16): `$route`, `$state`, `$source` with its
// path, `$message` with its key and values, `$formula` with named inputs. A literal is the form's own control. The draft holds whatever is typed, and the
// server's diagnostics say what is wrong with it: this editor checks nothing.
import { Button, Field, Input, NativeSelect, Textarea, useT } from '@kn/ui';
import { type ReactNode, useId, useState } from 'react';
import { useBuilder } from './context.tsx';

export const BINDING_KINDS = ['$route', '$state', '$source', '$message', '$formula'] as const;
export type BindingKind = (typeof BINDING_KINDS)[number];

/** What a `$message` value may be: a binding, never a formula (spec p2/41 → Copy). */
const VALUE_KINDS: readonly BindingKind[] = ['$route', '$state', '$source'];

type Binding = Readonly<Record<string, unknown>>;

export const isBinding = (value: unknown): value is Binding =>
  typeof value === 'object' &&
  value !== null &&
  !Array.isArray(value) &&
  BINDING_KINDS.some((kind) => Object.hasOwn(value, kind));

/** A `$message` binding: its text is a `ui-messages` row, edited in place by the inspector. */
export const isMessage = (value: unknown): value is Binding & { readonly $message: string } =>
  isBinding(value) && typeof value.$message === 'string';

const kindOf = (binding: Binding): BindingKind =>
  BINDING_KINDS.find((kind) => Object.hasOwn(binding, kind)) ?? '$route';

export function emptyBinding(kind: BindingKind): Binding {
  return kind === '$source'
    ? { $source: '', path: [] }
    : kind === '$formula'
      ? { $formula: '', inputs: {} }
      : { [kind]: '' };
}

/** A path as typed: dot-separated, with a number for an index. */
const parsePath = (text: string): readonly (string | number)[] =>
  text === '' ? [] : text.split('.').map((part) => (/^[0-9]+$/.test(part) ? Number(part) : part));

/** A `$message` binding's key, picked from the author's catalog or typed, and its named values. */
function MessageBinding({ value, onChange }: { readonly value: Binding; readonly onChange: (value: Binding) => void }) {
  const t = useT();
  const id = useId();
  const keys = useBuilder((current) => current.messages?.messages);
  const [name, setName] = useState('');
  const values: Readonly<Record<string, Binding>> =
    typeof value.values === 'object' && value.values !== null && !Array.isArray(value.values)
      ? (value.values as Readonly<Record<string, Binding>>)
      : {};
  const entries = Object.entries(values);
  const setValues = (next: Readonly<Record<string, Binding>>) => {
    const { values: _old, ...rest } = value;
    onChange(Object.keys(next).length === 0 ? rest : { ...rest, values: next });
  };
  return (
    <>
      <Field id={`${id}-key`} label={t('core.builder.messageKey')}>
        {(aria) => (
          <Input
            {...aria}
            list={`${id}-keys`}
            value={String(value.$message ?? '')}
            onChange={(event) => onChange({ ...value, $message: event.target.value })}
          />
        )}
      </Field>
      <datalist id={`${id}-keys`}>
        {Object.keys(keys ?? {}).map((key) => (
          <option key={key} value={key} />
        ))}
      </datalist>
      <fieldset className="grid gap-2">
        <legend className="text-xs text-muted-foreground">{t('core.builder.messageValues')}</legend>
        {entries.map(([entry, binding]) => (
          <div key={entry} className="grid gap-1">
            <span className="text-sm">{entry}</span>
            <BindingEditor
              kinds={VALUE_KINDS}
              value={binding}
              onChange={(next) => setValues({ ...values, [entry]: next })}
            />
            <Button
              variant="secondary"
              size="sm"
              onClick={() => {
                const { [entry]: _removed, ...rest } = values;
                setValues(rest);
              }}
            >
              {t('core.builder.valueRemove', { name: entry })}
            </Button>
          </div>
        ))}
        <div className="flex items-end gap-1">
          <Field id={`${id}-value`} label={t('core.builder.valueName')} className="flex-1">
            {(aria) => <Input {...aria} value={name} onChange={(event) => setName(event.target.value)} />}
          </Field>
          <Button
            variant="secondary"
            size="sm"
            disabled={name === '' || Object.hasOwn(values, name)}
            onClick={() => {
              setValues({ ...values, [name]: emptyBinding('$state') });
              setName('');
            }}
          >
            {t('core.builder.valueAdd')}
          </Button>
        </div>
      </fieldset>
    </>
  );
}

export function BindingEditor({
  value,
  onChange,
  kinds = BINDING_KINDS,
}: {
  readonly value: Binding;
  readonly onChange: (value: Binding) => void;
  /** The kinds offered; a `$message` value offers no formula. */
  readonly kinds?: readonly BindingKind[];
}): ReactNode {
  const t = useT();
  const id = useId();
  const kind = kindOf(value);
  const state = useBuilder((current) => current.history.present.state);
  const sources = useBuilder((current) => current.history.present.sources);
  return (
    <div className="grid gap-2">
      <Field id={`${id}-kind`} label={t('core.builder.bindingKind')}>
        {(aria) => (
          <NativeSelect
            {...aria}
            value={kind}
            onChange={(event) => onChange(emptyBinding(event.target.value as BindingKind))}
          >
            {kinds.map((option) => (
              <option key={option} value={option}>
                {option}
              </option>
            ))}
          </NativeSelect>
        )}
      </Field>
      {kind === '$route' ? (
        <Field id={`${id}-route`} label={t('core.builder.routeParameter')}>
          {(aria) => (
            <Input
              {...aria}
              value={String(value.$route ?? '')}
              onChange={(event) => onChange({ $route: event.target.value })}
            />
          )}
        </Field>
      ) : null}
      {kind === '$state' ? (
        <Field id={`${id}-state`} label={t('core.builder.stateEntry')}>
          {(aria) => (
            <NativeSelect
              {...aria}
              value={String(value.$state ?? '')}
              onChange={(event) => onChange({ $state: event.target.value })}
            >
              <option value="" />
              {Object.keys(state).map((name) => (
                <option key={name} value={name}>
                  {name}
                </option>
              ))}
            </NativeSelect>
          )}
        </Field>
      ) : null}
      {kind === '$source' ? (
        <>
          <Field id={`${id}-source`} label={t('core.builder.source')}>
            {(aria) => (
              <NativeSelect
                {...aria}
                value={String(value.$source ?? '')}
                onChange={(event) => onChange({ ...value, $source: event.target.value })}
              >
                <option value="" />
                {Object.keys(sources).map((name) => (
                  <option key={name} value={name}>
                    {name}
                  </option>
                ))}
              </NativeSelect>
            )}
          </Field>
          <Field id={`${id}-path`} label={t('core.builder.sourcePath')}>
            {(aria) => (
              <Input
                {...aria}
                value={((value.path ?? []) as readonly unknown[]).join('.')}
                onChange={(event) => onChange({ ...value, path: parsePath(event.target.value) })}
              />
            )}
          </Field>
        </>
      ) : null}
      {kind === '$message' ? <MessageBinding value={value} onChange={onChange} /> : null}
      {kind === '$formula' ? (
        <Field id={`${id}-formula`} label={t('core.builder.formula')}>
          {(aria) => (
            <Textarea
              {...aria}
              value={String(value.$formula ?? '')}
              onChange={(event) => onChange({ ...value, $formula: event.target.value })}
            />
          )}
        </Field>
      ) : null}
    </div>
  );
}
