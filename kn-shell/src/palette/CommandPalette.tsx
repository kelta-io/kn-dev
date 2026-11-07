// The command palette (spec p2/22 → Command palette): Ctrl/Cmd+K or the header's button, in both
// chromes. WAI-ARIA combobox with a listbox; it reads no setup file, and a choice navigates by
// route name, so a setup route loads its bundle as any navigation does.
import type { UiMenuItems } from '@kn/sdk';
import { Button, Dialog, Icon, Input, useT } from '@kn/ui';
import { type KeyboardEvent, type ReactNode, useEffect, useId, useMemo, useState } from 'react';
import { useShellNavigation } from '../router/navigation.ts';
import { useShell } from '../shell/context.tsx';
import { type PaletteOption, search } from './results.ts';

export function CommandPalette({ items }: { readonly items: UiMenuItems }): ReactNode {
  const t = useT();
  const { routes, setupCategories, favorites } = useShell();
  const navigation = useShellNavigation();
  const [open, setOpen] = useState(false);
  const [text, setText] = useState('');
  const [index, setIndex] = useState(0);
  const listId = useId();

  useEffect(() => {
    const onKey = (event: globalThis.KeyboardEvent) => {
      if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === 'k') {
        event.preventDefault();
        setOpen(true);
      }
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, []);

  const groups = useMemo(
    () => search(text, { routes: routes.rows, categories: setupCategories, menu: items, favorites }),
    [text, routes.rows, setupCategories, items, favorites],
  );
  const options = groups.flatMap((group) => group.options);
  const selected = options[Math.min(index, options.length - 1)];

  const close = (next: boolean) => {
    setOpen(next);
    if (!next) {
      setText('');
      setIndex(0);
    }
  };
  const choose = (option: PaletteOption) => {
    close(false);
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
      <Button
        variant="ghost"
        size="icon"
        testId="command-palette-button"
        aria-label={t('shell.palette.open')}
        title={t('shell.palette.open')}
        onClick={() => setOpen(true)}
      >
        <Icon name="search" />
      </Button>
      <Dialog open={open} onOpenChange={close} title={t('shell.palette.title')} testId="command-palette">
        <Input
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
            <div key={group.source} role="group" aria-label={t(`shell.palette.source.${group.source}`)}>
              <p className="px-2 font-medium text-muted-fg text-xs">{t(`shell.palette.source.${group.source}`)}</p>
              {group.options.map((option) => (
                // The input keeps focus and handles the keys (the combobox pattern).
                // biome-ignore lint/a11y/useKeyWithClickEvents: keyboard goes through the combobox
                <div
                  key={`${group.source}:${option.id}`}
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
          {options.length === 0 ? <p className="px-2 text-muted-fg text-sm">{t('shell.palette.empty')}</p> : null}
        </div>
      </Dialog>
    </>
  );
}
