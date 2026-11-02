// The setup hub (`core.setup-hub`, was `shell.setup-hub`: spec p2/09a D11; spec p1/11 → Setup hub; R26, C7), generated from the enabled
// route rows with a `setupCategory` the caller may open, grouped by category. Entries, pins and
// recents are keyed by route name. Stats come from `params.stats`.
import { RouteLink } from '@kn/blocks';
import { filterParam, type JsonApiListDocument, type QueryPair, recordsQuery, useApi } from '@kn/sdk';
import {
  byOrderThenName,
  mayOpen,
  type PageProps,
  type RouteRow as UiRouteRow,
  type SetupCategory as UiSetupCategoryRow,
  useLocalStorage,
  useMessages,
  usePermissions,
  useRouteTable,
} from '@kn/shell-api';
import { Button, Card, Icon, Input, Page, PageHeader, Section, Skeleton, Tabs, TabsPanel, useT } from '@kn/ui';
import { useQueries } from '@tanstack/react-query';
import { type ReactNode, useMemo, useState } from 'react';
import { SETUP_MESSAGES } from './messages.ts';
import { type StatSpec, statSpecs } from './parts.tsx';
import { readShortcuts, SETUP_PINNED_KEY, SETUP_RECENT_KEY, togglePinned } from './shortcuts.ts';

const ALL = 'all';

interface Category {
  readonly row: UiSetupCategoryRow;
  readonly entries: readonly UiRouteRow[];
}

const titleOf = (row: UiRouteRow): string => row.title ?? row.name;

function matches(row: UiRouteRow, search: string): boolean {
  const needle = search.trim().toLowerCase();
  return (
    needle === '' ||
    titleOf(row).toLowerCase().includes(needle) ||
    (row.description ?? '').toLowerCase().includes(needle)
  );
}

function Stats({ stats }: { readonly stats: readonly StatSpec[] }): ReactNode {
  const t = useT();
  const client = useApi();
  const permissions = usePermissions();
  const readable = stats.filter((stat) => permissions.objectPermissions[stat.collection]?.canRead !== false);
  const results = useQueries({
    queries: readable.map((stat) => {
      const query: QueryPair[] = [
        ['page[size]', '1'],
        ...Object.entries(stat.filter).map(([f, v]) => filterParam(f, 'eq', v)),
      ];
      return recordsQuery(client, stat.collection, query);
    }),
  });
  if (readable.length === 0) {
    return null;
  }
  return (
    <Section title={t('shell.setup.stats')}>
      <div data-testid="setup-stats" className="grid grid-cols-2 gap-4 sm:grid-cols-4">
        {readable.map((stat, index) => {
          const result = results[index];
          // A stat the caller may not read is left out (spec Setup hub).
          if (result?.isError === true) {
            return null;
          }
          const data = result?.data as JsonApiListDocument | undefined;
          return (
            <Card key={`${stat.collection}:${stat.label}`} className="flex flex-col gap-1">
              <span className="text-muted-fg text-xs uppercase tracking-wide">{stat.label}</span>
              {data === undefined ? (
                <span aria-busy="true">
                  <Skeleton className="h-7 w-12" />
                </span>
              ) : (
                <span className="font-semibold text-2xl">
                  {t('shell.setup.count', { count: data.meta.totalCount })}
                </span>
              )}
            </Card>
          );
        })}
      </div>
    </Section>
  );
}

function EntryLink({ row, testId }: { readonly row: UiRouteRow; readonly testId: string }): ReactNode {
  return (
    <RouteLink route={row.name} testId={testId} className="flex items-start gap-3 rounded-md p-2 hover:bg-accent">
      <Icon name={row.icon} className="mt-0.5 text-primary" />
      <span className="flex flex-col">
        <span className="font-medium text-fg">{titleOf(row)}</span>
        {row.description === null ? null : <span className="text-muted-fg text-sm">{row.description}</span>}
      </span>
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
      <ul className="grid gap-1 sm:grid-cols-2 lg:grid-cols-4">
        {shown.map((row) => (
          <li key={row.name}>
            <EntryLink row={row} testId={`${prefix}${row.name}`} />
          </li>
        ))}
      </ul>
    </Section>
  );
}

export function SetupHub(props: PageProps): ReactNode {
  useMessages(SETUP_MESSAGES);
  const t = useT();
  const { rows, setupCategories } = useRouteTable();
  const permissions = usePermissions();
  const localStorage = useLocalStorage();
  const stats = useMemo(() => statSpecs(props.stats), [props.stats]);
  const [search, setSearch] = useState('');
  const [group, setGroup] = useState(ALL);
  const [pinned, setPinned] = useState(() => readShortcuts(localStorage, SETUP_PINNED_KEY));
  const [recent] = useState(() => readShortcuts(localStorage, SETUP_RECENT_KEY));

  const entries = useMemo(
    () => rows.filter((row) => row.setupCategory !== null && mayOpen(row, permissions.systemPermissions)),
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

  const body = (
    <div className="flex flex-col gap-6">
      {groups.map((name) => {
        const inGroup = visible.filter((category) => category.row.group === name);
        return inGroup.length === 0 ? null : (
          <div key={name} data-testid={`setup-group-${name}`} className="grid gap-4 md:grid-cols-2">
            {inGroup.map((category) => (
              <Card
                key={category.row.name}
                testId={`setup-category-${category.row.name}`}
                className="flex flex-col gap-2"
              >
                <h2 className="flex items-center gap-2 font-semibold text-fg">
                  <Icon name={category.row.icon} className="text-muted-fg" />
                  {category.row.displayName}
                </h2>
                {category.row.description === null ? null : (
                  <p className="text-muted-fg text-sm">{category.row.description}</p>
                )}
                <ul className="flex flex-col gap-1">
                  {category.entries.map((row) => {
                    const isPinned = pinned.includes(row.name);
                    return (
                      <li key={row.name} className="flex items-start gap-1">
                        <div className="min-w-0 flex-1">
                          <EntryLink row={row} testId={`setup-item-${row.name}`} />
                        </div>
                        <Button
                          variant="ghost"
                          size="icon"
                          testId={`setup-pin-${row.name}`}
                          aria-pressed={isPinned}
                          aria-label={t(isPinned ? 'shell.setup.unpin' : 'shell.setup.pin', { title: titleOf(row) })}
                          onClick={() => setPinned(togglePinned(localStorage, row.name))}
                        >
                          <Icon name="pin" className={isPinned ? 'text-primary' : 'text-muted-fg'} />
                        </Button>
                      </li>
                    );
                  })}
                </ul>
              </Card>
            ))}
          </div>
        );
      })}
      {visible.length === 0 ? <p className="text-muted-fg text-sm">{t('shell.setup.noMatches')}</p> : null}
    </div>
  );

  return (
    <Page testId="setup-home-page">
      <PageHeader title={t('shell.setup.title')} description={t('shell.setup.description')} />
      <Stats stats={stats} />
      <div className="flex max-w-md items-center gap-2">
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
      <Shortcuts title={t('shell.setup.pinned')} names={pinned} rows={byName} prefix="setup-pinned-" />
      <Shortcuts title={t('shell.setup.recent')} names={recent} rows={byName} prefix="setup-recent-" />
      {groups.length < 2 ? (
        body
      ) : (
        <Tabs
          value={group}
          onValueChange={setGroup}
          label={t('shell.setup.groups')}
          tabs={[
            { value: ALL, label: t('shell.setup.all'), testId: 'setup-filter-all' },
            ...groups.map((name) => ({ value: name, label: name, testId: `setup-filter-${name}` })),
          ]}
        >
          <TabsPanel value={group}>{body}</TabsPanel>
        </Tabs>
      )}
    </Page>
  );
}
