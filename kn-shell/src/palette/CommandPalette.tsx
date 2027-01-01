// The command palette (spec p2/22 → Command palette): Ctrl/Cmd+K or the frame's search button, in
// both chromes. WAI-ARIA combobox with a listbox; it reads no setup file, and a choice navigates by
// route name, so a setup route loads its bundle as any navigation does.
//
// Records (kn-dev spec p2/32 → §9.10, R15, C13): after a 300 ms pause in typing the palette
// searches records, one group per collection after the manifest's groups, and links to the full
// results page. A hit opens through its collection's record route. A failed search shows an error
// line, never "nothing found". Reports (kn-dev spec p11/07 R22) are a group of their own, asked beside
// the records: neither waits for the other or fails with it. The body mounts only while the dialog is open, so a closed palette
// reads nothing.
import type { UiMenuItems } from '@kn/sdk';
import { Button, Dialog, Icon, Input, useT } from '@kn/ui';
import { type KeyboardEvent, type ReactNode, useEffect, useId, useMemo, useState } from 'react';
import { useFrame, useIconOnly } from '../chrome/framePlace.ts';
import { useShellNavigation } from '../router/navigation.ts';
import {
  groupHits,
  hitRoute,
  REPORT_ROUTE,
  SEARCH_ROUTE,
  useCollectionLabels,
  useDebounced,
  useRecordSearch,
  useReportSearch,
} from '../search/search.ts';
import { useShell } from '../shell/context.tsx';
import { type PaletteOption, search } from './results.ts';

/** The shortcut as the user's keyboard prints it. */
const SHORTCUT = /Mac|iPhone|iPad/.test(globalThis.navigator?.platform ?? '') ? '\u2318K' : 'Ctrl K';

export function CommandPalette({ items }: { readonly items: UiMenuItems }): ReactNode {
  const t = useT();
  const [open, setOpen] = useState(false);
  const covered = useFrame()?.covered === true;
  const iconOnly = useIconOnly();

  useEffect(() => {
    if (covered) return undefined;
    const onKey = (event: globalThis.KeyboardEvent) => {
      if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === 'k') {
        event.preventDefault();
        setOpen(true);
      }
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [covered]);

  if (covered) {
    return null;
  }
  return (
    <>
      <Button
        variant={iconOnly ? 'ghost' : 'secondary'}
        size={iconOnly ? 'icon' : 'sm'}
        testId="command-palette-button"
        aria-keyshortcuts="Control+K Meta+K"
        title={t('shell.palette.open')}
        className={iconOnly ? 'mx-auto flex' : 'justify-start text-muted-fg'}
        onClick={() => setOpen(true)}
      >
        <Icon name="search" />
        <span className={iconOnly ? 'sr-only' : 'min-w-0 flex-1 truncate text-start'}>{t('shell.palette.open')}</span>
        {iconOnly ? null : (
          <kbd aria-hidden className="font-sans text-xs">
            {SHORTCUT}
          </kbd>
        )}
      </Button>
      <Dialog open={open} onOpenChange={setOpen} title={t('shell.palette.title')} testId="command-palette">
        {open ? <PaletteBody items={items} onClose={() => setOpen(false)} /> : null}
      </Dialog>
    </>
  );
}

interface Group {
  /** The group's key and its `palette-group-<key>` test id. */
  readonly key: string;
  readonly label: string;
  readonly options: readonly PaletteOption[];
}

function PaletteBody({ items, onClose }: { readonly items: UiMenuItems; readonly onClose: () => void }): ReactNode {
  const t = useT();
  const { routes, setupCategories, favorites } = useShell();
  const navigation = useShellNavigation();
  const [text, setText] = useState('');
  const [index, setIndex] = useState(0);
  const listId = useId();

  const searchable = navigation.has(SEARCH_ROUTE);
  const settled = useDebounced(text).trim();
  const hits = useRecordSearch(settled, searchable);
  const reportable = navigation.has(REPORT_ROUTE);
  const reports = useReportSearch(settled, reportable);
  const labels = useCollectionLabels();

  const groups = useMemo<readonly Group[]>(() => {
    const manifest = search(text, { routes: routes.rows, categories: setupCategories, menu: items, favorites }).map(
      (group) => ({ key: group.source, label: t(`shell.palette.source.${group.source}`), options: group.options }),
    );
    const records = groupHits(hits.data ?? [], labels).flatMap((group) => {
      const options = group.hits.flatMap((hit): PaletteOption[] => {
        const target = hitRoute(hit, (collection) => navigation.recordRoute?.(collection, hit.id) ?? null);
        return target === null
          ? []
          : [{ id: `record-${hit.type}-${hit.id}`, label: hit.meta.label, route: target.route, params: target.params }];
      });
      return options.length === 0 ? [] : [{ key: `records-${group.collection}`, label: group.label, options }];
    });
    const found = (reports.data ?? []).map(
      ({ id, label }): PaletteOption => ({ id: `report-${id}`, label, route: REPORT_ROUTE, params: { id } }),
    );
    const ofReports = found.length === 0 ? [] : [{ key: 'reports', label: t('shell.palette.reports'), options: found }];
    return [...manifest, ...records, ...ofReports];
  }, [text, routes.rows, setupCategories, items, favorites, hits.data, reports.data, labels, navigation, t]);
  const options = groups.flatMap((group) => group.options);
  const selected = options[Math.min(index, options.length - 1)];
  // Records or reports still on their way, or failed: "nothing found" would not be true.
  const pending = (searchable && hits.isPending) || (reportable && reports.isPending);
  const waiting = (searchable || reportable) && text.trim() !== '' && (text.trim() !== settled || pending);
  const failed = searchable && settled !== '' && hits.isError;
  const reportsFailed = reportable && settled !== '' && reports.isError;

  const choose = (option: PaletteOption) => {
    onClose();
    navigation.navigate(option.route, option.params, { query: option.query });
  };
  const onKeyDown = (event: KeyboardEvent<HTMLInputElement>) => {
    if (event.key === 'ArrowDown' || event.key === 'ArrowUp') {
      event.preventDefault();
      const step = event.key === 'ArrowDown' ? 1 : -1;
      setIndex((Math.min(index, options.length - 1) + step + options.length) % Math.max(options.length, 1));
    } else if (event.key === 'Enter' && selected !== undefined) {
      event.preventDefault();
      choose(selected);
    }
  };

  return (
    <>
      <Input
        // Focus the combobox when the user opens the palette, before typing or using arrow keys.
        autoFocus
        testId="palette-input"
        role="combobox"
        aria-label={t('shell.palette.input')}
        aria-expanded={options.length > 0}
        aria-controls={listId}
        aria-autocomplete="list"
        {...(selected === undefined ? {} : { 'aria-activedescendant': `${listId}-${selected.id}` })}
        value={text}
        onChange={(event) => {
          setText(event.target.value);
          setIndex(0);
        }}
        onKeyDown={onKeyDown}
      />
      <div id={listId} role="listbox" aria-label={t('shell.palette.results')} className="mt-2 flex flex-col gap-2">
        {groups.map((group) => (
          // biome-ignore lint/a11y/useSemanticElements: a listbox's option group, not a fieldset
          <div key={group.key} role="group" aria-label={group.label} data-testid={`palette-group-${group.key}`}>
            <p className="px-2 font-medium text-muted-fg text-xs">{group.label}</p>
            {group.options.map((option) => (
              // The input keeps focus and handles the keys (the combobox pattern).
              // biome-ignore lint/a11y/useKeyWithClickEvents: keyboard goes through the combobox
              <div
                key={`${group.key}:${option.id}`}
                id={`${listId}-${option.id}`}
                role="option"
                tabIndex={-1}
                aria-selected={option === selected}
                data-testid={`palette-option-${option.id}`}
                className={`cursor-pointer rounded-sm px-2 py-1.5 text-sm ${option === selected ? 'bg-accent' : ''}`}
                onClick={() => choose(option)}
              >
                {option.label}
              </div>
            ))}
          </div>
        ))}
        {options.length === 0 && !waiting && !failed && !reportsFailed ? (
          <p className="px-2 text-muted-fg text-sm">{t('shell.palette.empty')}</p>
        ) : null}
      </div>
      {failed ? (
        <p role="alert" data-testid="palette-search-error" className="mt-2 px-2 text-danger text-sm">
          {t('shell.palette.searchFailed')}
        </p>
      ) : null}
      {reportsFailed ? (
        <p role="status" data-testid="palette-reports-error" className="mt-2 px-2 text-muted-fg text-sm">
          {t('shell.palette.reportsFailed')}
        </p>
      ) : null}
      {searchable && settled !== '' ? (
        <a
          href={`${navigation.href(SEARCH_ROUTE)}?${new URLSearchParams({ q: settled }).toString()}`}
          data-testid="palette-all-results"
          className="mt-2 block px-2 text-primary text-sm hover:underline"
          onClick={(event) => {
            event.preventDefault();
            onClose();
            navigation.navigate(SEARCH_ROUTE, {}, { query: { q: settled } });
          }}
        >
          {t('shell.palette.allResults', { text: settled })}
        </a>
      ) : null}
    </>
  );
}
