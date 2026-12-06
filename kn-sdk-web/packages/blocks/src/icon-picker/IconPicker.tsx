/**
 * `kn.icon-picker` (kn-dev spec p8/14 R13): the control of every member marked `x-kn-icon`, drawn
 * by `JsonSchemaForm` in the setup area. It loads the icon set (kn-protocol `ui/icons/icon-set.json`,
 * a symlink) on first open, searches names, aliases and tags, shows Icons and Flags tabs (a
 * country's name in the user's locale), and keeps the user's 12 most recent picks in the own
 * setting `ui.icons.recent`. Code only, and loaded lazily: it never joins a facade's static
 * closure (kn-shell's budget B5).
 */
import { useApi } from '@kn/sdk/react';
import {
  Button,
  cn,
  type FieldAria,
  Icon,
  Input,
  Popover,
  Skeleton,
  TabList,
  TabsPanel,
  useLocale,
  useT,
} from '@kn/ui';
import { useQuery, useQueryClient } from '@tanstack/react-query';
import { type KeyboardEvent, type ReactNode, useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { useBlocks } from '../context.tsx';
import { updateOwnSetting } from '../own-setting.ts';
import { gridIndex } from './grid.ts';
import { type IconSet, iconMatches, type PickerItem, recentOf, withRecent } from './search.ts';

export const ICONS_RECENT = 'ui.icons.recent';
/** The grid's columns. */
export const COLUMNS = 8;
/** At most this many matches are drawn; each icon outside the chrome set loads its own module. */
export const MAX_SHOWN = 96;

let iconSet: Promise<IconSet> | undefined;

/** The icon set, read once per page (a lazy chunk of its own). */
function loadIconSet(): Promise<IconSet> {
  iconSet ??= import('./icon-set.json').then((module) => module.default as IconSet);
  return iconSet;
}

export interface IconPickerProps extends Partial<Omit<FieldAria, 'id'>> {
  /** The chosen icon name, or null for none. */
  readonly value: string | null;
  /** A pick or Clear: the new name, or null. */
  readonly onChange: (value: string | null) => void;
  readonly disabled?: boolean | undefined;
  /** The trigger's id, for a `Field`'s label. */
  readonly id?: string | undefined;
  readonly testId?: string | undefined;
}

/**
 * Keyboard: the trigger opens the picker with the search focused; Tab moves to the tabs and the
 * grid; in the grid the arrows move focus, Home and End go to the row's ends, Ctrl+Home and
 * Ctrl+End to the grid's; Enter or Space picks; Escape closes. ARIA: a WAI-ARIA grid with one tab
 * stop (roving focus), each cell named by its icon or country.
 */
export function IconPicker({ value, onChange, disabled, id, testId = 'kn-icon-picker', ...aria }: IconPickerProps) {
  const t = useT();
  const [open, setOpen] = useState(false);
  const recent = useRecentIcons();
  const pick = (name: string) => {
    onChange(name);
    recent.add(name);
    setOpen(false);
  };
  return (
    <div data-testid={testId} className="flex min-w-0 items-center gap-2">
      <Popover
        open={open}
        onOpenChange={setOpen}
        testId={`${testId}-panel`}
        className="w-[22rem] max-w-[calc(100vw-2rem)]"
        trigger={
          <Button
            id={id}
            {...aria}
            variant="secondary"
            disabled={disabled === true}
            testId={`${testId}-trigger`}
            aria-haspopup="dialog"
          >
            {value === null ? (
              t('blocks.iconPicker.choose')
            ) : (
              <>
                <Icon name={value} />
                <span className="truncate font-mono text-xs">{value}</span>
              </>
            )}
          </Button>
        }
      >
        {open ? <PickerPanel value={value} recent={recent.names} onPick={pick} testId={testId} /> : null}
      </Popover>
      {value === null ? null : (
        <Button
          variant="ghost"
          size="sm"
          disabled={disabled === true}
          testId={`${testId}-clear`}
          onClick={() => onChange(null)}
        >
          {t('blocks.iconPicker.clear')}
        </Button>
      )}
    </div>
  );
}

/** The user's recent picks: the boot settings' value, then this session's writes. */
function useRecentIcons(): { readonly names: readonly string[]; add(name: string): void } {
  const { settings } = useBlocks();
  const client = useApi();
  const queries = useQueryClient();
  const key = useMemo(() => ['kn', client.slug, 'icons-recent'] as const, [client.slug]);
  const initial = recentOf(settings[ICONS_RECENT]);
  const current = useQuery({
    queryKey: key,
    queryFn: () => initial,
    initialData: initial,
    staleTime: Number.POSITIVE_INFINITY,
  });
  const add = useCallback(
    (name: string) => {
      queries.setQueryData<readonly string[]>(key, (previous) => withRecent(previous ?? [], name));
      updateOwnSetting(client, ICONS_RECENT, recentOf, (list) => withRecent(list, name)).catch((error: unknown) => {
        console.warn('@kn/blocks: the recent icon was not saved', error);
      });
    },
    [client, queries, key],
  );
  return { names: current.data, add };
}

type Tab = 'icons' | 'flags';

function PickerPanel({
  value,
  recent,
  onPick,
  testId,
}: {
  readonly value: string | null;
  readonly recent: readonly string[];
  readonly onPick: (name: string) => void;
  readonly testId: string;
}): ReactNode {
  const t = useT();
  const locale = useLocale();
  const [set, setSet] = useState<IconSet | null>(null);
  const [failed, setFailed] = useState(false);
  const [query, setQuery] = useState('');
  const [tab, setTab] = useState<Tab>(value?.startsWith('flag:') === true ? 'flags' : 'icons');
  useEffect(() => {
    let live = true;
    loadIconSet().then(
      (loaded) => live && setSet(loaded),
      () => live && setFailed(true),
    );
    return () => {
      live = false;
    };
  }, []);
  const countries = useMemo(() => countryNames(locale), [locale]);
  const matches = useMemo(
    () => (set === null ? [] : iconMatches(set, tab, query, (code) => countries(code))),
    [set, tab, query, countries],
  );
  return (
    <div className="grid gap-3">
      <Input
        type="search"
        autoFocus
        value={query}
        onChange={(event) => setQuery(event.target.value)}
        aria-label={t('blocks.iconPicker.search')}
        placeholder={t('blocks.iconPicker.search')}
        data-testid={`${testId}-search`}
      />
      {recent.length === 0 || query.trim() !== '' ? null : (
        <div className="grid gap-1">
          <span className="font-medium text-muted-fg text-xs">{t('blocks.iconPicker.recent')}</span>
          <IconGrid
            label={t('blocks.iconPicker.recent')}
            items={recent.map((name) => ({ value: name, label: name }))}
            value={value}
            onPick={onPick}
            testId={`${testId}-recent`}
          />
        </div>
      )}
      <TabList
        value={tab}
        onValueChange={(next) => setTab(next === 'flags' ? 'flags' : 'icons')}
        label={t('blocks.iconPicker.kinds')}
        tabs={[
          { value: 'icons', label: t('blocks.iconPicker.icons'), testId: `${testId}-tab-icons` },
          { value: 'flags', label: t('blocks.iconPicker.flags'), testId: `${testId}-tab-flags` },
        ]}
      >
        {(['icons', 'flags'] as const).map((kind) => (
          <TabsPanel key={kind} value={kind}>
            {failed ? (
              <p className="m-0 text-danger text-sm">{t('blocks.iconPicker.failed')}</p>
            ) : set === null ? (
              <Skeleton className="h-40 w-full" />
            ) : matches.length === 0 ? (
              <p className="m-0 text-muted-fg text-sm">{t('blocks.iconPicker.none')}</p>
            ) : (
              <div className="grid gap-2">
                <div className="max-h-64 overflow-y-auto">
                  <IconGrid
                    label={kind === 'icons' ? t('blocks.iconPicker.icons') : t('blocks.iconPicker.flags')}
                    items={matches.slice(0, MAX_SHOWN)}
                    value={value}
                    onPick={onPick}
                    testId={`${testId}-grid`}
                  />
                </div>
                {matches.length > MAX_SHOWN ? (
                  <p role="status" className="m-0 text-muted-fg text-xs">
                    {t('blocks.iconPicker.truncated', { count: MAX_SHOWN })}
                  </p>
                ) : null}
              </div>
            )}
          </TabsPanel>
        ))}
      </TabList>
    </div>
  );
}

/** Each code's country name in `locale` (the runtime's without one); the code when unknown. */
function countryNames(locale: string | undefined): (code: string) => string {
  let names: Intl.DisplayNames | null = null;
  try {
    names = new Intl.DisplayNames(locale === undefined ? undefined : [locale], { type: 'region' });
  } catch {
    names = null;
  }
  return (code) => {
    const upper = code.toUpperCase();
    try {
      return names?.of(upper) ?? upper;
    } catch {
      return upper;
    }
  };
}

/** A WAI-ARIA grid of icons, one tab stop, `COLUMNS` cells a row. */
function IconGrid({
  label,
  items,
  value,
  onPick,
  testId,
}: {
  readonly label: string;
  readonly items: readonly PickerItem[];
  readonly value: string | null;
  readonly onPick: (name: string) => void;
  readonly testId: string;
}): ReactNode {
  // The tab stop: the chosen icon, else the first; a new list of matches starts again there.
  const signature = items.map((item) => item.value).join(' ');
  const [focus, setFocus] = useState<{ readonly signature: string; readonly index: number } | null>(null);
  const cells = useRef<(HTMLButtonElement | null)[]>([]);
  const current =
    focus !== null && focus.signature === signature
      ? Math.min(focus.index, items.length - 1)
      : Math.max(
          0,
          items.findIndex((item) => item.value === value),
        );
  const setActive = (index: number) => setFocus({ signature, index });
  const onKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
    const next = gridIndex(event.key, current, items.length, COLUMNS, event.ctrlKey || event.metaKey);
    if (next === null) return;
    event.preventDefault();
    setActive(next);
    cells.current[next]?.focus();
  };
  const rows: PickerItem[][] = [];
  for (let start = 0; start < items.length; start += COLUMNS) {
    rows.push(items.slice(start, start + COLUMNS));
  }
  return (
    // biome-ignore lint/a11y/useSemanticElements: the WAI-ARIA grid pattern; a table's cells may not take an interactive role
    <div role="grid" aria-label={label} data-testid={testId} onKeyDown={onKeyDown} className="grid gap-1">
      {rows.map((row, rowIndex) => (
        // biome-ignore lint/a11y/useSemanticElements: a row of the grid pattern, as above
        // biome-ignore lint/a11y/useFocusableInteractive: focus moves among the cells' buttons (roving focus)
        <div role="row" key={row[0]?.value ?? rowIndex} className="grid grid-cols-8 gap-1">
          {row.map((item, column) => {
            const index = rowIndex * COLUMNS + column;
            return (
              // biome-ignore lint/a11y/useSemanticElements: a cell of the grid pattern, as above
              // biome-ignore lint/a11y/useFocusableInteractive: the cell's button takes the focus (roving focus)
              <div role="gridcell" key={item.value} aria-selected={item.value === value}>
                <button
                  type="button"
                  ref={(element) => {
                    cells.current[index] = element;
                  }}
                  tabIndex={index === current ? 0 : -1}
                  aria-label={item.label}
                  title={item.label}
                  data-value={item.value}
                  onClick={() => onPick(item.value)}
                  onFocus={() => setActive(index)}
                  className={cn(
                    'inline-flex size-9 items-center justify-center rounded-md text-fg hover:bg-accent focus-visible:outline-2 focus-visible:outline-ring',
                    item.value === value && 'bg-accent ring-1 ring-primary',
                  )}
                >
                  <Icon name={item.value} {...(item.value.startsWith('flag:') ? {} : { className: 'size-5' })} />
                </button>
              </div>
            );
          })}
        </div>
      ))}
    </div>
  );
}
