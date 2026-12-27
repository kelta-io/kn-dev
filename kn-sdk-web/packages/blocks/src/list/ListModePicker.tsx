import { Button, Icon, Menu, MenuRadioGroup, useT } from '@kn/ui';
import type { ReactNode } from 'react';
import { isListMode, LIST_MODES, type ListMode } from './state.ts';

export interface ListModePickerProps {
  /** The list's mode. */
  readonly value?: ListMode | undefined;
  /** The modes offered, in order; default every mode. */
  readonly modes?: readonly ListMode[] | undefined;
  /** The mode picked. */
  readonly onChange?: ((value: ListMode) => void) | undefined;
  readonly testId?: string | undefined;
}

export interface ListModeMenuProps extends Omit<ListModePickerProps, 'modes'> {
  /** The modes with their labels, as a record list's render model gives them. */
  readonly options: ReadonlyArray<{ readonly value: string; readonly label: string }>;
}

const ICONS: Readonly<Record<ListMode, string>> = {
  table: 'table',
  split: 'panel-left',
  kanban: 'layers',
  calendar: 'calendar',
  gallery: 'layout-grid',
};

/**
 * The list's mode switcher (spec p2/28 → Mode switcher): a menu of the table, split list, board, calendar and
 * gallery. Test ids: `mode-switcher` (the button that opens it), `mode-<mode>`.
 */
export function ListModePicker({ modes = LIST_MODES, ...rest }: ListModePickerProps): ReactNode {
  const t = useT();
  return <ListModeMenu {...rest} options={modes.map((mode) => ({ value: mode, label: t(`blocks.mode.${mode}`) }))} />;
}

/** The switcher from labelled modes: `ListModePicker`'s, and the view path's `kn.record-list`. */
export function ListModeMenu({
  value = 'table',
  onChange,
  options,
  testId = 'mode-switcher',
}: ListModeMenuProps): ReactNode {
  const t = useT();
  const offered = options.filter((option): option is { readonly value: ListMode; readonly label: string } =>
    isListMode(option.value),
  );
  const label = offered.find((option) => option.value === value)?.label ?? t(`blocks.mode.${value}`);
  return (
    <Menu
      align="end"
      items={[]}
      trigger={
        <Button variant="secondary" size="sm" testId={testId} aria-label={t('blocks.mode.switch', { mode: label })}>
          <Icon name={ICONS[value]} />
          {label}
          <Icon name="chevron-down" />
        </Button>
      }
    >
      <MenuRadioGroup
        value={value}
        onValueChange={(next) => {
          if (isListMode(next)) onChange?.(next);
        }}
        options={offered.map((option) => ({
          value: option.value,
          label: option.label,
          testId: `mode-${option.value}`,
        }))}
      />
    </Menu>
  );
}
