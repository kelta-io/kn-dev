/**
 * `kn.home-reports` (kn-dev spec p11/07 R9, R10): a person's own reports on Home. The core keeps the list
 * and every text; this draws a card for each, opens its report when it comes near the screen, and keeps
 * the focus on the card that moved.
 */
import type { RenderModelHomeReports, RenderModelHomeReportsCard, RenderModelHomeReportsPicker } from '@kn/protocol';
import {
  Button,
  Dialog,
  ErrorMessage,
  Field,
  Icon,
  Input,
  LiveRegion,
  Menu,
  Section,
  Skeleton,
  Tooltip,
  useT,
} from '@kn/ui';
import { type ReactNode, useEffect, useId, useRef, useState } from 'react';
import { useBlocks } from '../context.tsx';
import type { ViewComponentProps } from '../view-runtime/registry.tsx';
import { NearReport } from './NearReport.tsx';

type Dispatch = ViewComponentProps['dispatch'];

const ICONS: Readonly<Record<RenderModelHomeReportsCard['menu'][number]['key'], string>> = {
  open: 'file-chart-column',
  refresh: 'refresh-cw',
  moveUp: 'arrow-up',
  moveDown: 'arrow-down',
  remove: 'trash-2',
};

function Card({
  card,
  onItem,
  menuRef,
}: {
  readonly card: RenderModelHomeReportsCard;
  readonly onItem: (item: RenderModelHomeReportsCard['menu'][number]) => void;
  readonly menuRef: (button: HTMLButtonElement | null) => void;
}): ReactNode {
  const t = useT();
  const heading = useId();
  // Unshared since the list was read: the session says so before the next read of the titles does.
  const [lost, setLost] = useState(false);
  const gone = card.gone || lost || card.target === null;
  return (
    <li className="min-w-0">
      <section
        data-testid="kn-home-reports-card"
        data-key={card.key}
        aria-labelledby={heading}
        className="flex min-w-0 flex-col gap-3 rounded-lg border border-border bg-surface p-4"
      >
        <div className="flex items-start justify-between gap-2">
          <h3
            id={heading}
            {...(gone ? { 'data-testid': 'kn-home-reports-gone' } : {})}
            className="m-0 min-w-0 break-words font-semibold text-sm"
          >
            {lost ? t('blocks.homeReports.gone') : card.title}
          </h3>
          <Menu
            trigger={
              <Button
                ref={menuRef}
                testId="kn-home-reports-menu"
                variant="ghost"
                size="icon"
                aria-label={card.menuLabel}
              >
                <Icon name="ellipsis" />
              </Button>
            }
            items={card.menu
              .filter(({ key }) => !lost || key === 'remove')
              .map((item) => ({
                key: item.key,
                label: item.label,
                icon: ICONS[item.key],
                testId: `kn-home-reports-menu-${item.key}`,
                ...(item.key === 'remove' ? { tone: 'danger' as const } : {}),
                onSelect: () => onItem(item),
              }))}
          />
        </div>
        {gone || card.target === null ? null : (
          <NearReport target={card.target} generation={card.generation} onGone={() => setLost(true)} />
        )}
      </section>
    </li>
  );
}

function Picker({
  picker,
  dispatch,
}: {
  readonly picker: RenderModelHomeReportsPicker;
  readonly dispatch: Dispatch;
}): ReactNode {
  const id = useId();
  return (
    <Dialog
      open
      testId="kn-home-reports-picker"
      title={picker.title}
      onOpenChange={(open) => {
        if (!open) dispatch('close');
      }}
    >
      <div className="flex flex-col gap-3">
        <Field id={id} label={picker.label}>
          {(aria) => (
            <Input
              {...aria}
              type="search"
              testId="kn-home-reports-search"
              value={picker.text}
              onChange={(event) => dispatch('search', { text: event.target.value })}
            />
          )}
        </Field>
        <p role="status" className="m-0 text-muted-fg text-sm empty:hidden">
          {picker.message}
        </p>
        {picker.status === 'loading' ? <Skeleton className="h-24 w-full" /> : null}
        <ul aria-label={picker.title} className="m-0 flex max-h-80 list-none flex-col gap-1 overflow-y-auto p-0">
          {picker.items.map((item) => (
            <li key={item.key}>
              <button
                type="button"
                data-testid="kn-home-reports-item"
                data-key={item.key}
                className="flex min-h-11 w-full flex-wrap items-baseline gap-x-2 rounded-md px-2 py-2 text-start text-sm hover:bg-accent"
                onClick={() => dispatch('choose', { key: item.key })}
              >
                <span className="font-medium">{item.label}</span>
                {item.owner === null ? null : <span className="text-muted-fg text-xs">{item.owner}</span>}
              </button>
            </li>
          ))}
        </ul>
      </div>
    </Dialog>
  );
}

export function HomeReportsNode({ model, dispatch }: ViewComponentProps<RenderModelHomeReports>): ReactNode {
  const { navigation } = useBlocks();
  const reasonId = useId();
  const menus = useRef(new Map<string, HTMLButtonElement>());
  const add = useRef<HTMLButtonElement>(null);
  // Where the focus belongs once the changed list is drawn: a card's menu, or the button below the cards.
  const focus = useRef<string | null>(null);
  const cards = model?.cards ?? [];
  const order = cards.map(({ key }) => key).join('\n');
  // biome-ignore lint/correctness/useExhaustiveDependencies: another order is what the focus waits for
  useEffect(() => {
    if (focus.current === null) return undefined;
    const wanted = focus.current;
    focus.current = null;
    // After the menu has closed and given the focus back to where its button stood.
    const timer = setTimeout(() => (menus.current.get(wanted) ?? add.current)?.focus(), 0);
    return () => clearTimeout(timer);
  }, [order]);
  if (model?.status === 'hidden') return null;
  if (model === undefined || model.status === 'loading') {
    return (
      <Section testId="kn-home-reports" title={model?.title ?? ''}>
        <Skeleton className="h-32 w-full" />
      </Section>
    );
  }
  if (model.status === 'error') {
    return (
      <Section testId="kn-home-reports" title={model.title ?? ''}>
        <ErrorMessage
          title={model.errorText ?? ''}
          onRetry={() => dispatch('$retry')}
          retryLabel={model.retryLabel ?? ''}
        />
      </Section>
    );
  }
  const choose = (index: number, item: RenderModelHomeReportsCard['menu'][number]): void => {
    const card = cards[index] as RenderModelHomeReportsCard;
    if (item.link !== undefined) {
      navigation.navigate(item.link.route, item.link.params, { query: item.link.query });
      return;
    }
    if (item.key === 'moveUp' || item.key === 'moveDown') focus.current = card.key;
    if (item.key === 'remove') focus.current = (cards[index + 1] ?? cards[index - 1])?.key ?? '';
    dispatch('menu', { key: card.key, action: item.key });
  };
  const button = model.add ?? null;
  const problem = model.problem ?? null;
  const picker = model.picker ?? null;
  return (
    <Section
      testId="kn-home-reports"
      title={model.title ?? ''}
      actions={
        button === null ? undefined : (
          <>
            <Tooltip content={button.disabled ?? button.label}>
              <Button
                ref={add}
                testId="kn-home-reports-add"
                variant="secondary"
                size="sm"
                {...(button.disabled === null
                  ? { onClick: () => dispatch('add') }
                  : { 'aria-disabled': true, 'aria-describedby': reasonId })}
              >
                <Icon name="plus" />
                {button.label}
              </Button>
            </Tooltip>
            {button.disabled === null ? null : (
              <span id={reasonId} className="sr-only">
                {button.disabled}
              </span>
            )}
          </>
        )
      }
    >
      <LiveRegion testId="kn-home-reports-announce" message={model.said ?? ''} />
      {problem === null ? null : (
        <p role="alert" className="m-0 text-danger text-sm">
          {problem}
        </p>
      )}
      {cards.length === 0 ? null : (
        <ul className="m-0 grid list-none grid-cols-1 items-start gap-4 p-0 min-[960px]:grid-cols-2">
          {cards.map((card, index) => (
            <Card
              key={card.key}
              card={card}
              onItem={(item) => choose(index, item)}
              menuRef={(element) => {
                if (element === null) menus.current.delete(card.key);
                else menus.current.set(card.key, element);
              }}
            />
          ))}
        </ul>
      )}
      {picker === null ? null : <Picker picker={picker} dispatch={dispatch} />}
    </Section>
  );
}
