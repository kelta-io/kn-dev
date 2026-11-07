// The binding editor (spec p2/35 R6): `$route`, `$state`, `$source` with its path, `$formula` with
// named inputs. A literal is the form's own control. The draft holds whatever is typed, and the
// server's diagnostics say what is wrong with it: this editor checks nothing.
import { Field, Input, NativeSelect, Textarea, useT } from '@kn/ui';
import { type ReactNode, useId } from 'react';
import { useBuilder } from './context.tsx';

export const BINDING_KINDS = ['$route', '$state', '$source', '$formula'] as const;
export type BindingKind = (typeof BINDING_KINDS)[number];

type Binding = Readonly<Record<string, unknown>>;

export const isBinding = (value: unknown): value is Binding =>
  typeof value === 'object' &&
  value !== null &&
  !Array.isArray(value) &&
  BINDING_KINDS.some((kind) => Object.hasOwn(value, kind));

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

export function BindingEditor({
  value,
  onChange,
}: {
  readonly value: Binding;
  readonly onChange: (value: Binding) => void;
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
            {BINDING_KINDS.map((option) => (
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
