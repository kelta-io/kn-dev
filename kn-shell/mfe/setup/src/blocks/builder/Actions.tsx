// The action editor (spec p2/35 R7): the definition's `actions`, in p2/29's forms. A route picks by
// name; `invoke` lists only installed adapters, and this build installs none yet.

import { useRouteTable } from '@kn/shell-api';
import { Button, Field, Input, NativeSelect, useT } from '@kn/ui';
import { type ReactNode, useId, useState } from 'react';
import { useBuilder, useBuilderStore } from './context.tsx';

const KINDS = ['navigate', 'setState', 'openDialog', 'closeDialog', 'toast', 'submitForm'] as const;
type Kind = (typeof KINDS)[number];

const FIELD_KEYS = {
  routeId: 'core.builder.action.routeId',
  name: 'core.builder.action.name',
  nodeId: 'core.builder.action.nodeId',
  message: 'core.builder.action.message',
} as const;

function blank(kind: Kind): Readonly<Record<string, unknown>> {
  switch (kind) {
    case 'navigate':
      return { kind, routeId: '' };
    case 'setState':
      return { kind, name: '', value: '' };
    case 'toast':
      return { kind, message: '', severity: 'info' };
    default:
      return { kind, nodeId: '' };
  }
}

/** The one text a form of action asks for: route, state entry, message or node. */
const FIELD = {
  navigate: 'routeId',
  setState: 'name',
  openDialog: 'nodeId',
  closeDialog: 'nodeId',
  toast: 'message',
  submitForm: 'nodeId',
} as const;

function ActionRow({
  id,
  action,
}: {
  readonly id: string;
  readonly action: Readonly<Record<string, unknown>>;
}): ReactNode {
  const t = useT();
  const control = useId();
  const store = useBuilderStore();
  const routes = useRouteTable();
  const kind = action.kind as Kind;
  const set = (next: Readonly<Record<string, unknown>>) =>
    store.edit((definition) => ({
      ...definition,
      actions: { ...definition.actions, [id]: next } as typeof definition.actions,
    }));
  const field = FIELD[kind];
  return (
    <div className="grid gap-1 rounded border border-border p-2">
      <span className="text-sm font-medium">{id}</span>
      <Field id={`${control}-kind`} label={t('core.builder.actionKind')}>
        {(aria) => (
          <NativeSelect {...aria} value={kind} onChange={(event) => set(blank(event.target.value as Kind))}>
            {KINDS.map((option) => (
              <option key={option} value={option}>
                {option}
              </option>
            ))}
          </NativeSelect>
        )}
      </Field>
      <Field id={`${control}-value`} label={t(FIELD_KEYS[field])}>
        {(aria) =>
          kind === 'navigate' ? (
            <NativeSelect
              {...aria}
              value={String(action.routeId ?? '')}
              onChange={(event) => set({ ...action, routeId: event.target.value })}
            >
              <option value="" />
              {routes.rows.map((row) => (
                <option key={row.name} value={row.name}>
                  {row.name}
                </option>
              ))}
            </NativeSelect>
          ) : (
            <Input
              {...aria}
              value={String(action[field] ?? '')}
              onChange={(event) => set({ ...action, [field]: event.target.value })}
            />
          )
        }
      </Field>
      <Button
        variant="secondary"
        size="sm"
        onClick={() =>
          store.edit((definition) => {
            const { [id]: _gone, ...actions } = definition.actions;
            return { ...definition, actions };
          })
        }
      >
        {t('core.builder.actionDelete', { name: id })}
      </Button>
    </div>
  );
}

export function ActionEditor(): ReactNode {
  const t = useT();
  const control = useId();
  const store = useBuilderStore();
  const actions = useBuilder((state) => state.history.present.actions);
  const [name, setName] = useState('');
  return (
    <div className="grid gap-2">
      {Object.entries(actions).map(([id, action]) => (
        <ActionRow key={id} id={id} action={action as unknown as Readonly<Record<string, unknown>>} />
      ))}
      <Field id={control} label={t('core.builder.actionName')}>
        {(aria) => <Input {...aria} value={name} onChange={(event) => setName(event.target.value)} />}
      </Field>
      <Button
        variant="secondary"
        size="sm"
        disabled={name === '' || Object.hasOwn(actions, name)}
        onClick={() => {
          store.edit((definition) => ({
            ...definition,
            actions: { ...definition.actions, [name]: blank('navigate') } as typeof definition.actions,
          }));
          setName('');
        }}
      >
        {t('core.builder.actionAdd')}
      </Button>
    </div>
  );
}
