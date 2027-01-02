// `kn.setup-directory` (spec p2/41, was the setup hub's body; spec p1/11 → Setup hub; R26, C7): the
// enabled route rows with a `setupCategory` the caller may open and a path that needs no parameter
// (kn-dev spec p8/43 R20, as `chrome/setupHome.ts` and the palette), grouped by the manifest's
// categories, with search, pinned and recent entries (`localStorage`, keyed by route name) and
// category-group tabs. With `layout: links` (kn-dev spec p8/36 R14, R15) the categories are columns
// of plain links, and a match in a description shows that description. The view puts the page header and the counts (`kn.setup-stats`) beside it.
import { RouteLink } from '@kn/blocks';
import type { ViewComponentProps } from '@kn/blocks/view-runtime';
import {
  byOrderThenName,
  mayOpen,
  type RouteRow as UiRouteRow,
  type SetupCategory as UiSetupCategoryRow,
  usePermissions,
  useRouteTable,
} from '@kn/shell-api';
import { useLocalStorage } from '@kn/shell-api/setup';
import { Button, Icon, Input, Section, Surface, TabList, TabsPanel, useT } from '@kn/ui';
import { type ReactNode, useMemo, useState } from 'react';
import { readShortcuts, SETUP_PINNED_KEY, SETUP_RECENT_KEY, togglePinned } from '../../../shortcuts.ts';

const ALL = 'all';

interface Category {
  readonly row: UiSetupCategoryRow;
  readonly entries: readonly UiRouteRow[];
}

const titleOf = (row: UiRouteRow): string => row.title ?? row.name;

/** Whether the description holds the searched words: the reason for a match, so it shows (R15). */
function describes(row: UiRouteRow, search: string): boolean {
  const needle = search.trim().toLowerCase();
  return needle !== '' && (row.description ?? '').toLowerCase().includes(needle);
}

function matches(row: UiRouteRow, search: string): boolean {
  const needle = search.trim().toLowerCase();
  return needle === '' || titleOf(row).toLowerCase().includes(needle) || describes(row, search);
}

const LINK = 'rounded-sm text-fg hover:text-primary hover:underline';

function EntryLink({ row, testId }: { readonly row: UiRouteRow; readonly testId: string }): ReactNode {
  return (
    <RouteLink
      route={row.name}
      testId={testId}
      className="group flex h-full items-start gap-2 rounded-sm px-2 py-1.5 transition-colors hover:bg-muted"
    >
      <span className="inline-flex size-6 shrink-0 items-center justify-center text-primary">
        <Icon name={row.icon} />
      </span>
      <span className="flex min-w-0 flex-1 flex-col gap-0.5">
        <span className="font-medium text-fg text-sm group-hover:text-primary">{titleOf(row)}</span>
        {row.description === null ? null : (
          <span className="text-muted-fg text-xs leading-relaxed">{row.description}</span>
        )}
      </span>
      <Icon name="chevron-right" className="mt-1 shrink-0 text-muted-fg group-hover:text-primary" />
    </RouteLink>
  );
}

function Shortcuts({
  title,
  names,
  rows,
  prefix,
}: {
  readonly title: string;
  readonly names: readonly string[];
  readonly rows: ReadonlyMap<string, UiRouteRow>;
  readonly prefix: string;
}): ReactNode {
  const shown = names.flatMap((name) => {
    const row = rows.get(name);
    return row === undefined ? [] : [row];
  });
  if (shown.length === 0) {
    return null;
  }
  return (
    <Section title={title}>
      <ul className="grid gap-2 md:grid-cols-2 xl:grid-cols-3">
        {shown.map((row) => (
          <li key={row.name} className="rounded-md border border-border bg-surface">
            <EntryLink row={row} testId={`${prefix}${row.name}`} />
          </li>
        ))}
      </ul>
    </Section>
  );
}

/** Pinned or recent pages as one line of links. */
function ShortcutLine({ title, names, rows, prefix }: Parameters<typeof Shortcuts>[0]): ReactNode {
  const shown = names.flatMap((name) => rows.get(name) ?? []);
  return shown.length === 0 ? null : (
    <section aria-label={title} className="flex flex-wrap items-baseline gap-x-4 gap-y-1 text-sm">
      <h2 className="text-muted-fg text-xs">{title}</h2>
      {shown.map((row) => (
        <RouteLink key={row.name} route={row.name} testId={`${prefix}${row.name}`} className={LINK}>
          {titleOf(row)}
        </RouteLink>
      ))}
    </section>
  );
}

function PinButton({
  row,
  pinned,
  onPin,
  className,
}: {
  readonly row: UiRouteRow;
  readonly pinned: boolean;
  readonly onPin: () => void;
  readonly className?: string;
}): ReactNode {
  const t = useT();
  return (
    <Button
      variant="ghost"
      size="icon"
      testId={`setup-pin-${row.name}`}
      aria-pressed={pinned}
      aria-label={t(pinned ? 'shell.setup.unpin' : 'shell.setup.pin', { title: titleOf(row) })}
      className={className}
      onClick={onPin}
    >
      <Icon name="pin" className={pinned ? 'text-primary' : 'text-muted-fg'} />
    </Button>
  );
}

/** The categories as columns of links that fill the width. */
function LinkColumns({
  categories,
  search,
  pinned,
  onPin,
}: {
  readonly categories: readonly Category[];
  readonly search: string;
  readonly pinned: readonly string[];
  readonly onPin: (name: string) => void;
}): ReactNode {
  return (
    <div className="columns-[13rem] gap-8">
      {categories.map((category) => (
        <section
          key={category.row.name}
          data-testid={`setup-category-${category.row.name}`}
          aria-labelledby={`setup-category-${category.row.name}`}
          className="mb-6 break-inside-avoid"
        >
          <h2 id={`setup-category-${category.row.name}`} className="mb-1 font-semibold text-fg text-sm">
            {category.row.displayName}
          </h2>
          <ul>
            {category.entries.map((row) => (
              <li key={row.name} className="group flex min-h-7 items-start gap-1">
                <span className="min-w-0 py-1 text-sm">
                  <RouteLink route={row.name} testId={`setup-item-${row.name}`} className={LINK}>
                    {titleOf(row)}
                  </RouteLink>
                  {describes(row, search) ? (
                    <span className="block text-muted-fg text-xs leading-relaxed">{row.description}</span>
                  ) : null}
                </span>
                <PinButton
                  row={row}
                  pinned={pinned.includes(row.name)}
                  onPin={() => onPin(row.name)}
                  className="opacity-0 focus-visible:opacity-100 group-hover:opacity-100 [@media(hover:none)]:opacity-100"
                />
              </li>
            ))}
          </ul>
        </section>
      ))}
    </div>
  );
}

export function SetupDirectory({ props }: ViewComponentProps): ReactNode {
  const t = useT();
  const links = props.layout === 'links';
  const { rows, setupCategories } = useRouteTable();
  const permissions = usePermissions();
  const localStorage = useLocalStorage();
  const [search, setSearch] = useState('');
  const [group, setGroup] = useState(ALL);
  const [pinned, setPinned] = useState(() => readShortcuts(localStorage, SETUP_PINNED_KEY));
  const [recent] = useState(() => readShortcuts(localStorage, SETUP_RECENT_KEY));

  const entries = useMemo(
    () =>
      rows.filter(
        (row) => row.setupCategory !== null && !row.path.includes(':') && mayOpen(row, permissions.systemPermissions),
      ),
    [rows, permissions],
  );
  const byName = useMemo(() => new Map(entries.map((row) => [row.name, row])), [entries]);
  const categories: Category[] = useMemo(
    () =>
      [...setupCategories].sort(byOrderThenName).map((row) => ({
        row,
        entries: entries.filter((entry) => entry.setupCategory === row.name).sort(byOrderThenName),
      })),
    [setupCategories, entries],
  );
  const groups = [...new Set(categories.filter((c) => c.entries.length > 0).map((c) => c.row.group))];

  const visible = categories
    .filter((category) => group === ALL || category.row.group === group)
    .map((category) => ({ ...category, entries: category.entries.filter((row) => matches(row, search)) }))
    .filter((category) => category.entries.length > 0);

  const pin = (name: string): void => setPinned(togglePinned(localStorage, name));
  const body = (
    <div className="flex flex-col gap-4">
      {groups.map((name) => {
        const inGroup = visible.filter((category) => category.row.group === name);
        return inGroup.length === 0 ? null : (
          <div key={name} data-testid={`setup-group-${name}`} className="grid gap-3 md:grid-cols-2">
            {inGroup.map((category) => (
              <Surface
                key={category.row.name}
                testId={`setup-category-${category.row.name}`}
                className="flex flex-col gap-2"
              >
                <h2 className="flex items-center gap-2 font-semibold text-fg text-sm">
                  <Icon name={category.row.icon} className="text-primary" />
                  {category.row.displayName}
                </h2>
                {category.row.description === null ? null : (
                  <p className="text-muted-fg text-sm">{category.row.description}</p>
                )}
                <ul className="-mx-1 flex flex-col gap-0.5 border-border/70 border-t pt-2">
                  {category.entries.map((row) => {
                    const isPinned = pinned.includes(row.name);
                    return (
                      <li key={row.name} className="flex items-center gap-1">
                        <div className="min-w-0 flex-1">
                          <EntryLink row={row} testId={`setup-item-${row.name}`} />
                        </div>
                        <PinButton row={row} pinned={isPinned} onPin={() => pin(row.name)} />
                      </li>
                    );
                  })}
                </ul>
              </Surface>
            ))}
          </div>
        );
      })}
      {visible.length === 0 ? <p className="text-muted-fg text-sm">{t('shell.setup.noMatches')}</p> : null}
    </div>
  );

  return (
    <div data-testid="setup-home-page" className="flex flex-col gap-4">
      <div className="flex w-full max-w-xl items-center gap-2">
        <Icon name="search" className="shrink-0 text-muted-fg" />
        <Input
          type="search"
          testId="setup-search-input"
          aria-label={t('shell.setup.search')}
          placeholder={t('shell.setup.search')}
          value={search}
          onChange={(event) => setSearch(event.target.value)}
        />
        {search === '' ? null : (
          <Button variant="ghost" size="sm" testId="setup-search-clear" onClick={() => setSearch('')}>
            {t('shell.setup.clear')}
          </Button>
        )}
      </div>
      {links ? (
        <>
          <ShortcutLine title={t('shell.setup.pinned')} names={pinned} rows={byName} prefix="setup-pinned-" />
          <ShortcutLine title={t('shell.setup.recent')} names={recent} rows={byName} prefix="setup-recent-" />
          {visible.length === 0 ? (
            <p className="text-muted-fg text-sm">{t('shell.setup.noMatches')}</p>
          ) : (
            <LinkColumns categories={visible} search={search} pinned={pinned} onPin={pin} />
          )}
        </>
      ) : (
        <>
          <Shortcuts title={t('shell.setup.pinned')} names={pinned} rows={byName} prefix="setup-pinned-" />
          <Shortcuts title={t('shell.setup.recent')} names={recent} rows={byName} prefix="setup-recent-" />
          {groups.length < 2 ? (
            body
          ) : (
            <TabList
              value={group}
              onValueChange={setGroup}
              label={t('shell.setup.groups')}
              tabs={[
                { value: ALL, label: t('shell.setup.all'), testId: 'setup-filter-all' },
                ...groups.map((name) => ({ value: name, label: name, testId: `setup-filter-${name}` })),
              ]}
            >
              <TabsPanel value={group}>{body}</TabsPanel>
            </TabList>
          )}
        </>
      )}
    </div>
  );
}
