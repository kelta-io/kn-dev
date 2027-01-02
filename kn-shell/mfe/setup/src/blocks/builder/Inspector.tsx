// The inspector (spec p2/35 R5–R7): a form generated from the node's `propsSchema` by the shared
// `JsonSchemaForm`, a binding toggle on `x-kn-bindable` props, `visible`, the descriptor's events
// and the keyboard's moves. A `$message` prop's text is edited in place (spec p2/41 → Copy): the
// field changes the copy, never the binding, and the builder's save writes it.
import { type FormField, type FormSchema, FormulaEditor, JsonSchemaForm } from '@kn/blocks';
import type { ViewDefinition } from '@kn/sdk';
import { Button, Field, Input, NativeSelect, useT } from '@kn/ui';
import { type ReactNode, useId, useState } from 'react';
import { ActionEditor } from './Actions.tsx';
import { BindingEditor, emptyBinding, isBinding, isMessage } from './Binding.tsx';
import { useBuilder, useBuilderStore } from './context.tsx';
import { descriptorOf, intoPlace } from './edits.ts';
import {
  type BuilderNode,
  type ComponentNode,
  locate,
  moveNode,
  outPlace,
  type Place,
  pointerTarget,
  removeNode,
  siblingPlace,
  updateNode,
} from './model.ts';
import { RECORD_FORM, recordAround } from './recordPage.ts';
import type { BuilderStore, Diagnostic } from './store.ts';

function Moves({ id }: { readonly id: string }): ReactNode {
  const t = useT();
  const store = useBuilderStore();
  useBuilder((state) => state.view.definition);
  const move = (place: Place | null) => {
    if (place !== null) {
      store.edit((definition) => moveNode(definition, id, place), t('core.builder.moved', { name: id }));
    }
  };
  const moves: readonly (readonly [string, Place | null])[] = [
    ['core.builder.moveUp', siblingPlace(store.definition, id, -1)],
    ['core.builder.moveDown', siblingPlace(store.definition, id, 1)],
    ['core.builder.moveIn', intoPlace(store, id)],
    ['core.builder.moveOut', outPlace(store.definition, id)],
  ];
  return (
    <div className="flex flex-wrap gap-1">
      {moves.map(([label, place]) => (
        <Button key={label} variant="secondary" size="sm" disabled={place === null} onClick={() => move(place)}>
          {t(label)}
        </Button>
      ))}
      <Button
        variant="secondary"
        size="sm"
        onClick={() => {
          store.select(null);
          store.edit((definition) => removeNode(definition, id), t('core.builder.removed', { name: id }));
        }}
      >
        {t('core.builder.delete')}
      </Button>
    </div>
  );
}

/** The text of a `$message` binding, in the author's locale, under the prop's own label. */
function MessageCopy({ messageKey, label }: { readonly messageKey: string; readonly label: string }): ReactNode {
  const t = useT();
  const id = useId();
  const store = useBuilderStore();
  const locale = useBuilder((state) => state.messages?.locale);
  const text = useBuilder((state) => store.copyText(messageKey, state));
  const refused = useBuilder((state) => Object.hasOwn(state.copyErrors, messageKey));
  const detail = useBuilder((state) => state.copyErrors[messageKey] ?? null);
  if (locale === undefined || messageKey === '') {
    return null;
  }
  return (
    <Field
      id={id}
      label={label}
      description={t('core.builder.copyNote', { key: messageKey, locale })}
      error={refused ? (detail ?? t('core.builder.copyRefused')) : undefined}
    >
      {(aria) => (
        <Input
          {...aria}
          data-testid={`builder-copy-${messageKey}`}
          value={text ?? ''}
          onChange={(event) => store.setCopy(messageKey, event.target.value)}
        />
      )}
    </Field>
  );
}

function BindableField({ field }: { readonly field: FormField }): ReactNode {
  const t = useT();
  const bound = isBinding(field.value);
  if (field.schema['x-kn-bindable'] !== true) {
    return field.control;
  }
  return (
    <div className="grid gap-1">
      {isMessage(field.value) ? <MessageCopy messageKey={field.value.$message} label={field.label} /> : null}
      {bound ? (
        <BindingEditor value={field.value as Readonly<Record<string, unknown>>} onChange={field.onChange} />
      ) : (
        field.control
      )}
      <Button variant="secondary" size="sm" onClick={() => field.onChange(bound ? undefined : emptyBinding('$route'))}>
        {t(bound ? 'core.builder.unbind' : 'core.builder.bind', { name: field.label })}
      </Button>
    </div>
  );
}

function Visible({ node }: { readonly node: BuilderNode }): ReactNode {
  const t = useT();
  const id = useId();
  const store = useBuilderStore();
  const set = (visible: unknown) =>
    store.edit((definition) =>
      updateNode(definition, node.id, (old) => {
        const { visible: _old, ...rest } = old;
        return (visible === undefined ? rest : { ...rest, visible }) as BuilderNode;
      }),
    );
  const bound = isBinding(node.visible);
  return (
    <div className="grid gap-1">
      <Field id={id} label={t('core.builder.visible')}>
        {(aria) => (
          <NativeSelect
            {...aria}
            value={bound ? 'bound' : node.visible === false ? 'hidden' : 'shown'}
            onChange={(event) => {
              const choice = event.target.value;
              set(choice === 'shown' ? undefined : choice === 'hidden' ? false : emptyBinding('$state'));
            }}
          >
            <option value="shown">{t('core.builder.visibleAlways')}</option>
            <option value="hidden">{t('core.builder.visibleNever')}</option>
            <option value="bound">{t('core.builder.visibleBound')}</option>
          </NativeSelect>
        )}
      </Field>
      {bound ? <BindingEditor value={node.visible as Readonly<Record<string, unknown>>} onChange={set} /> : null}
    </div>
  );
}

/**
 * `visibleWhen` (kn-dev spec p8/40 R30, R32): a formula over the record of the block around the node,
 * with paths through its references on a record page and its own fields only on a form (R41).
 */
function VisibleWhen({ node }: { readonly node: ComponentNode }): ReactNode {
  const t = useT();
  const store = useBuilderStore();
  const around = recordAround(
    useBuilder((state) => state.view.definition),
    node.id,
  );
  const problem = useBuilder((state) =>
    state.diagnostics.find((item) => {
      const target = pointerTarget(state.view.definition, item.pointer);
      return target.node === node.id && target.field === '/visibleWhen';
    }),
  );
  const sample = useBuilder((state) => state.previewRecord);
  const [adding, setAdding] = useState(false);
  const stored = node.visibleWhen;
  const outside = around === null || around.own;
  if (outside && stored === undefined) return null;
  const set = (expression: string) =>
    store.edit((definition) =>
      updateNode(definition, node.id, (old) => {
        const { visibleWhen: _old, ...rest } = old as ComponentNode;
        return expression === '' ? rest : { ...rest, visibleWhen: expression };
      }),
    );
  return (
    <section
      className="grid gap-1"
      aria-label={t('core.builder.visibleWhen')}
      data-testid={`builder-visible-when-${node.id}`}
    >
      <h3 className="text-sm font-medium">{t('core.builder.visibleWhen')}</h3>
      <p className="text-xs text-muted-foreground">{t('core.builder.visibleWhenHint')}</p>
      {outside ? <code className="text-sm">{stored}</code> : null}
      {!outside && (adding || stored !== undefined) ? (
        <FormulaEditor
          collection={around.collection}
          usedBy={around.block === RECORD_FORM ? 'form-visible-when' : 'visible-when'}
          value={{ expression: stored ?? '', returnType: 'BOOLEAN' }}
          returnTypeFixed
          sample={sample ?? undefined}
          onChange={(next) => set(next.expression)}
        />
      ) : null}
      {problem === undefined ? null : (
        <p role="alert" className="text-sm text-danger">
          {problem.message}
        </p>
      )}
      {adding || stored !== undefined ? (
        <Button
          variant="secondary"
          size="sm"
          onClick={() => {
            setAdding(false);
            set('');
          }}
        >
          {t('core.builder.visibleWhenRemove')}
        </Button>
      ) : (
        <Button variant="secondary" size="sm" onClick={() => setAdding(true)}>
          {t('core.builder.visibleWhenAdd')}
        </Button>
      )}
    </section>
  );
}

function Events({ node, store }: { readonly node: ComponentNode; readonly store: BuilderStore }): ReactNode {
  const t = useT();
  const events = descriptorOf(store, node.type)?.events ?? [];
  const actions = useBuilder((state) => state.view.definition.actions);
  const wire = (event: string, ids: readonly string[]) =>
    store.edit((definition) =>
      updateNode(definition, node.id, (old) => {
        const { [event]: _old, ...rest } = (old as ComponentNode).events;
        return { ...(old as ComponentNode), events: ids.length === 0 ? rest : { ...rest, [event]: [...ids] } };
      }),
    );
  if (events.length === 0) {
    return null;
  }
  return (
    <section className="grid gap-2">
      <h3 className="text-sm font-medium">{t('core.builder.events')}</h3>
      {events.map((event) => {
        const wired = node.events[event.name] ?? [];
        return (
          <div key={event.name} className="grid gap-1">
            <span className="text-xs text-muted-foreground">{event.name}</span>
            {wired.map((action, index) => (
              <div key={action} className="flex items-center gap-1">
                <span className="flex-1 text-sm">{action}</span>
                <Button
                  variant="secondary"
                  size="sm"
                  disabled={index === 0}
                  aria-label={t('core.builder.actionEarlier', { name: action })}
                  onClick={() =>
                    wire(event.name, [
                      ...wired.slice(0, index - 1),
                      action,
                      wired[index - 1] as string,
                      ...wired.slice(index + 1),
                    ])
                  }
                >
                  {t('core.builder.earlier')}
                </Button>
                <Button
                  variant="secondary"
                  size="sm"
                  aria-label={t('core.builder.actionRemove', { name: action })}
                  onClick={() =>
                    wire(
                      event.name,
                      wired.filter((item) => item !== action),
                    )
                  }
                >
                  {t('core.builder.remove')}
                </Button>
              </div>
            ))}
            <NativeSelect
              aria-label={t('core.builder.addAction', { event: event.name })}
              value=""
              onChange={(change) => wire(event.name, [...wired, change.target.value])}
            >
              <option value="">{t('core.builder.addActionHint')}</option>
              {Object.keys(actions)
                .filter((id) => !wired.includes(id))
                .map((id) => (
                  <option key={id} value={id}>
                    {id}
                  </option>
                ))}
            </NativeSelect>
          </div>
        );
      })}
      <ActionEditor />
    </section>
  );
}

function propErrors(
  definition: ViewDefinition,
  id: string,
  diagnostics: readonly Diagnostic[],
): Readonly<Record<string, string>> {
  const errors: Record<string, string> = {};
  for (const item of diagnostics) {
    const target = pointerTarget(definition, item.pointer);
    if (target.node === id && target.field?.startsWith('/props') === true) {
      errors[target.field.slice('/props'.length)] = item.message;
    }
  }
  return errors;
}

function ComponentProps({ node }: { readonly node: ComponentNode }): ReactNode {
  const store = useBuilderStore();
  const diagnostics = useBuilder((state) => state.diagnostics);
  const schema = useBuilder((state) => state.catalog.find((entry) => entry.key === node.type)?.propsSchema);
  const sources = useBuilder((state) => state.view.definition.sources);
  const sample = useBuilder((state) => state.previewRecord);
  if (schema === undefined) {
    return null;
  }
  return (
    <>
      <JsonSchemaForm
        record={recordAround(store.definition, node.id)?.collection}
        sources={sources as Readonly<Record<string, unknown>>}
        sample={sample ?? undefined}
        reorderableArrays
        schema={schema as FormSchema}
        idPrefix={`builder-prop-${node.id}`}
        value={node.props}
        errors={propErrors(store.definition, node.id, diagnostics)}
        onChange={(props) =>
          store.edit((definition) => updateNode(definition, node.id, (old) => ({ ...(old as ComponentNode), props })))
        }
        renderField={(field) => <BindableField key={field.pointer} field={field} />}
      />
      <Events node={node} store={store} />
    </>
  );
}

function TextValue({ node }: { readonly node: Extract<BuilderNode, { kind: 'text' }> }): ReactNode {
  const t = useT();
  const id = useId();
  const store = useBuilderStore();
  const set = (value: unknown) =>
    store.edit((definition) => updateNode(definition, node.id, (old) => ({ ...old, value }) as BuilderNode));
  const bound = isBinding(node.value);
  return (
    <div className="grid gap-1">
      {isMessage(node.value) ? <MessageCopy messageKey={node.value.$message} label={t('core.builder.text')} /> : null}
      {bound ? (
        <BindingEditor value={node.value as Readonly<Record<string, unknown>>} onChange={set} />
      ) : (
        <Field id={id} label={t('core.builder.text')}>
          {(aria) => <Input {...aria} value={String(node.value)} onChange={(event) => set(event.target.value)} />}
        </Field>
      )}
      <Button variant="secondary" size="sm" onClick={() => set(bound ? '' : emptyBinding('$route'))}>
        {t(bound ? 'core.builder.unbind' : 'core.builder.bind', { name: t('core.builder.text') })}
      </Button>
    </div>
  );
}

export function Inspector(): ReactNode {
  const store = useBuilderStore();
  const schema = useBuilder((state) => state.schema);
  const t = useT();
  const node = useBuilder((state) =>
    state.selected === null ? undefined : locate(state.view.definition, state.selected)?.node,
  );
  return (
    <section
      data-testid="builder-inspector"
      aria-label={t('core.builder.inspector')}
      className="grid content-start gap-3"
    >
      {node === undefined ? (
        <p className="text-sm text-muted-foreground">{t('core.builder.nothingSelected')}</p>
      ) : (
        <>
          <header className="flex items-center justify-between gap-2">
            <div>
              <div className="text-xs text-muted-foreground">{t('core.builder.inspector')}</div>
              <h2 className="font-semibold">
                {node.kind === 'component'
                  ? String(
                      node.props.label ??
                        node.props.title ??
                        schema?.fields.find((field) => field.name === node.props.field)?.displayName ??
                        descriptorOf(store, node.type)?.displayName ??
                        node.type,
                    )
                  : t('core.builder.text')}
              </h2>
            </div>
            <Button variant="ghost" size="sm" onClick={() => store.select(null)}>
              {t('core.credentialTest.close')}
            </Button>
          </header>
          {node.kind === 'component' ? <ComponentProps node={node} /> : <TextValue node={node} />}
          <Visible node={node} />
          {node.kind === 'component' ? <VisibleWhen key={`when-${node.id}`} node={node} /> : null}
          <Moves id={node.id} />
        </>
      )}
    </section>
  );
}
