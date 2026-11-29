import type { RenderModelMenuTree } from '@kn/protocol';
import { classifyError } from '@kn/sdk';
import { Button, ErrorMessage, Icon, Input, NativeSelect, Skeleton, Stack, useT } from '@kn/ui';
import type { ReactNode } from 'react';
import { useBlocks } from './context.tsx';
import { apiErrorOf } from './list/ModelBodies.tsx';
import type { ViewComponentProps } from './view-runtime/registry.tsx';

type ModelRow = NonNullable<RenderModelMenuTree['rows']>[number];
type ReadyModel = Required<RenderModelMenuTree>;
type Send = (name: string, payload?: unknown) => void;

function NodeRow({
  row,
  members,
  model,
  send,
  root,
}: {
  readonly row: ModelRow;
  /** A group's rows. */
  readonly members: readonly ModelRow[];
  readonly model: ReadyModel;
  readonly send: Send;
  readonly root: string;
}): ReactNode {
  const t = useT();
  const testId = `${root}-item-${row.key}`;
  const key = row.key;
  const button = (name: string, icon: string, label: string, disabled: boolean, event: string): ReactNode => (
    <Button
      variant="ghost"
      size="icon"
      testId={`${testId}-${name}`}
      aria-label={t(label)}
      title={t(label)}
      disabled={disabled}
      onClick={() => send(event, { key })}
    >
      <Icon name={icon} />
    </Button>
  );
  return (
    <div
      role="treeitem"
      tabIndex={-1}
      aria-level={row.level}
      aria-selected={false}
      data-testid={testId}
      className="flex flex-col gap-1"
    >
      <div className="flex flex-wrap items-center gap-2">
        <NativeSelect
          aria-label={t('blocks.menu.kind')}
          testId={`${testId}-kind`}
          value={row.kind}
          onChange={(event) => send('setKind', { key, kind: event.target.value })}
        >
          {model.kinds.map((option) => (
            <option key={option} value={option}>
              {t(`blocks.menu.kind.${option}`)}
            </option>
          ))}
        </NativeSelect>
        {row.kind === 'source' ? null : (
          <Input
            aria-label={t('blocks.menu.label')}
            testId={`${testId}-label`}
            value={row.label ?? ''}
            onChange={(event) => send('setLabel', { key, label: event.target.value })}
          />
        )}
        {row.kind === 'link' ? (
          <>
            <Input
              aria-label={t('blocks.menu.route')}
              testId={`${testId}-route`}
              list={`${testId}-routes`}
              value={row.route ?? ''}
              onChange={(event) => send('setRoute', { key, route: event.target.value })}
            />
            <datalist id={`${testId}-routes`}>
              {model.routes.map((route) => (
                <option key={route.name} value={route.name}>
                  {route.title}
                </option>
              ))}
            </datalist>
            {row.params.map((param) => (
              <Input
                key={param.name}
                aria-label={param.name}
                testId={`${testId}-param-${param.name}`}
                list={`${testId}-collections`}
                value={param.value}
                onChange={(event) => send('setParam', { key, name: param.name, value: event.target.value })}
              />
            ))}
            {row.params.length === 0 ? null : (
              <datalist id={`${testId}-collections`}>
                {model.collections.map((collection) => (
                  <option key={collection.name} value={collection.name}>
                    {collection.title}
                  </option>
                ))}
              </datalist>
            )}
          </>
        ) : null}
        {row.kind === 'source' ? (
          <NativeSelect
            aria-label={t('blocks.menu.source')}
            testId={`${testId}-source`}
            value={row.source ?? ''}
            onChange={(event) => send('setSource', { key, source: event.target.value })}
          >
            {model.sources.map((source) => (
              <option key={source} value={source}>
                {t(`blocks.menu.source.${source}`)}
              </option>
            ))}
          </NativeSelect>
        ) : null}
        {row.kind === 'action' ? (
          <NativeSelect
            aria-label={t('blocks.menu.action')}
            testId={`${testId}-action`}
            value={row.action ?? ''}
            onChange={(event) => send('setAction', { key, action: event.target.value })}
          >
            {model.actions.map((action) => (
              <option key={action} value={action}>
                {t(`blocks.menu.action.${action}`)}
              </option>
            ))}
          </NativeSelect>
        ) : null}
        {button('up', 'arrow-up', 'blocks.menu.up', !row.canMoveUp, 'moveUp')}
        {button('down', 'arrow-down', 'blocks.menu.down', !row.canMoveDown, 'moveDown')}
        {row.canIndent ? button('indent', 'chevron-right', 'blocks.menu.indent', false, 'indent') : null}
        {row.canOutdent ? button('outdent', 'chevron-left', 'blocks.menu.outdent', false, 'outdent') : null}
        {button('remove', 'trash', 'blocks.menu.remove', false, 'remove')}
      </div>
      {row.errors.map((message) => (
        <p key={message} role="alert" data-testid={`${testId}-error`} className="text-danger text-sm">
          {message}
        </p>
      ))}
      {row.kind === 'group' ? (
        // biome-ignore lint/a11y/useSemanticElements: the tree pattern's nested list, not a fieldset
        <div role="group" className="ml-6 flex flex-col gap-2">
          {members.map((member) => (
            <NodeRow key={member.key} row={member} members={[]} model={model} send={send} root={root} />
          ))}
        </div>
      ) : null}
    </div>
  );
}

/** The model's flat rows as top-level rows, each with the level-2 rows that follow it. */
function grouped(rows: readonly ModelRow[]): readonly { readonly row: ModelRow; readonly members: ModelRow[] }[] {
  const out: { row: ModelRow; members: ModelRow[] }[] = [];
  for (const row of rows) {
    const last = out[out.length - 1];
    if (row.level === 2 && last !== undefined) {
      last.members.push(row);
    } else {
      out.push({ row, members: [] });
    }
  }
  return out;
}

/**
 * The failed row read as `BlockError` draws one (spec p1/11 §Errors): `403` the access-denied page,
 * `404` the not-found page, busy "The service is busy. Try again.", else the detail and the request
 * id. Retry only when the core says the read may be tried again.
 */
function MenuError({ error, onRetry }: { readonly error: RenderModelMenuTree['error']; onRetry(): void }): ReactNode {
  const t = useT();
  const { fallbacks } = useBlocks();
  const failure = apiErrorOf(error);
  const kind = classifyError(failure);
  if (kind === 'forbidden') {
    return <fallbacks.Forbidden />;
  }
  if (kind === 'not-found') {
    return <fallbacks.NotFound what="record" />;
  }
  return (
    <ErrorMessage
      title={kind === 'busy' ? t('blocks.error.busy') : t('blocks.error.title')}
      detail={kind === 'busy' ? null : failure.detail}
      requestId={failure.requestId}
      {...(error?.retryable === true ? { onRetry } : {})}
    />
  );
}

/**
 * `kn.menu-tree` in a view (spec p2/22 → Editor, kn-dev spec p2/46 R25): the core reads the row,
 * the routes and the collections and keeps the draft; this draws `render-models/kn.menu-tree.v1`
 * and sends each edit with its item's `{key}`, `add {kind}` and `save`. The core says "Saved".
 */
export function MenuTreeNode({ model, dispatch }: ViewComponentProps<RenderModelMenuTree>): ReactNode {
  const t = useT();
  const testId = 'menu-tree';
  if (model === undefined || model.data === 'pending') {
    return <Skeleton testId={`${testId}-loading`} className="h-40 w-full" />;
  }
  if (model.data === 'error') {
    return <MenuError error={model.error} onRetry={() => dispatch('$retry')} />;
  }
  const ready = model as ReadyModel;
  return (
    <Stack data-testid={testId}>
      <div role="tree" aria-label={t('blocks.menu.tree')} className="flex flex-col gap-2">
        {grouped(ready.rows).map(({ row, members }) => (
          <NodeRow key={row.key} row={row} members={members} model={ready} send={dispatch} root={testId} />
        ))}
      </div>
      {ready.summary.map((message) => (
        <p key={message} role="alert" data-testid={`${testId}-error`} className="text-danger text-sm">
          {message}
        </p>
      ))}
      <div className="flex gap-2">
        <Button variant="secondary" testId={`${testId}-add`} onClick={() => dispatch('add', { kind: 'link' })}>
          <Icon name="plus" />
          {t('blocks.menu.addLink')}
        </Button>
        <Button variant="secondary" testId={`${testId}-add-group`} onClick={() => dispatch('add', { kind: 'group' })}>
          <Icon name="plus" />
          {t('blocks.menu.addGroup')}
        </Button>
        <Button testId={`${testId}-save`} disabled={!ready.dirty || ready.saving} onClick={() => dispatch('save')}>
          {t('blocks.menu.save')}
        </Button>
      </div>
    </Stack>
  );
}
