import type { RenderModelTagInput } from '@kn/protocol';
import { Button, Checkbox, cn, Dialog, Icon, Label } from '@kn/ui';
import { type KeyboardEvent, type ReactNode, useId, useRef, useState } from 'react';
import { useSizeClass } from '../layout/useSizeClass.ts';
import { Announce, notReady } from '../value-input/shared.tsx';
import type { ViewComponentProps } from '../view-runtime/registry.tsx';

type Ready = Extract<RenderModelTagInput, { status: 'ready' }>;

/**
 * `kn.tag-input` (kn-dev spec p2/45 R9–R11) over the core's model: the chosen values as chips,
 * each with a "Remove <label>" button, before a WAI-ARIA combobox whose listbox is
 * `aria-multiselectable`. Backspace in an empty input focuses the last chip; Backspace or Delete
 * on a chip removes it. At compact, choosing opens a dialog with a search field and a checklist.
 * Every edit is an event (`search`, `toggle`, `add`, `remove`); the core decides what is offered
 * and what is written, and announces it in the polite live region.
 */
export function TagInputNode(node: ViewComponentProps<RenderModelTagInput>): ReactNode {
  const pending = notReady(node.model, 'kn-tag-input');
  if (pending !== undefined || node.model?.status !== 'ready') return pending ?? null;
  return <TagInputReady {...node} model={node.model} />;
}

function TagInputReady({
  model,
  dispatch,
}: ViewComponentProps<RenderModelTagInput> & { readonly model: Ready }): ReactNode {
  const id = useId();
  const input = useRef<HTMLInputElement>(null);
  const chips = useRef<(HTMLLIElement | null)[]>([]);
  const [open, setOpen] = useState(false);
  const [active, setActive] = useState(0);
  const [root, size] = useSizeClass<HTMLDivElement>();
  const ready = model;
  const compact = size === 'compact';
  const listbox = `${id}-listbox`;
  const optionId = (index: number) => `${id}-option-${index}`;

  const show = () => {
    if (ready.disabled) return;
    if (!open && ready.source === 'collection') dispatch('search', { text: ready.query });
    setOpen(true);
  };
  const removeAt = (index: number) => {
    const chip = ready.chips[index];
    if (chip === undefined) return;
    dispatch('remove', { value: chip.value });
    const next = chips.current[index - 1] ?? null;
    if (next !== null) next.focus();
    else input.current?.focus();
  };
  const onChipKey = (event: KeyboardEvent<HTMLLIElement>, index: number) => {
    if (event.key === 'Backspace' || event.key === 'Delete') {
      event.preventDefault();
      removeAt(index);
    } else if (event.key === 'ArrowRight' || event.key === 'Escape') {
      event.preventDefault();
      (chips.current[index + 1] ?? input.current)?.focus();
    } else if (event.key === 'ArrowLeft') {
      event.preventDefault();
      chips.current[index - 1]?.focus();
    }
  };
  const onInputKey = (event: KeyboardEvent<HTMLInputElement>) => {
    const count = ready.options.length;
    switch (event.key) {
      case 'Backspace':
        if (event.currentTarget.value === '' && ready.chips.length > 0) {
          event.preventDefault();
          setOpen(false);
          chips.current[ready.chips.length - 1]?.focus();
        }
        return;
      case 'ArrowDown':
        event.preventDefault();
        if (!open) show();
        else setActive((index) => Math.min(count - 1, index + 1));
        return;
      case 'ArrowUp':
        event.preventDefault();
        setActive((index) => Math.max(0, index - 1));
        return;
      case 'Escape':
        if (open) {
          event.preventDefault();
          setOpen(false);
        }
        return;
      case 'Enter': {
        event.preventDefault();
        const option = open ? ready.options[active] : undefined;
        if (option !== undefined && !option.disabled) dispatch('toggle', { value: option.value });
        else if (ready.source === 'free' && ready.query.trim() !== '') dispatch('add', { value: ready.query });
        return;
      }
      default:
    }
  };

  const chipList =
    ready.chips.length === 0 ? null : (
      <ul aria-labelledby={`${id}-label`} className="m-0 flex list-none flex-wrap gap-1 p-0">
        {ready.chips.map((chip, index) => (
          <li
            key={chip.value}
            ref={(element) => {
              chips.current[index] = element;
            }}
            tabIndex={-1}
            data-testid="kn-tag-input-chip"
            data-value={chip.value}
            data-known={String(chip.known)}
            onKeyDown={(event) => onChipKey(event, index)}
            className={cn(
              'inline-flex items-center gap-1 rounded-full border border-input-border bg-muted px-2 py-0.5 text-sm focus-visible:outline-2 focus-visible:outline-ring',
              chip.known ? null : 'font-mono',
            )}
          >
            <span>{chip.label}</span>
            {ready.disabled ? null : (
              <button
                type="button"
                tabIndex={-1}
                aria-label={chip.removeLabel}
                className="inline-flex size-5 items-center justify-center rounded-full hover:bg-bg"
                onClick={() => removeAt(index)}
              >
                <Icon name="x" className="size-3" />
              </button>
            )}
          </li>
        ))}
      </ul>
    );

  const options = ready.options.map((option, index) => (
    // biome-ignore lint/a11y/useKeyWithClickEvents: the keyboard works on the input (aria-activedescendant), as the combobox pattern says
    <div
      key={option.value}
      id={optionId(index)}
      role="option"
      tabIndex={-1}
      aria-selected={option.selected}
      {...(option.disabled ? { 'aria-disabled': true } : {})}
      data-testid="kn-tag-input-option"
      data-value={option.value}
      className={cn(
        'flex cursor-pointer items-center gap-2 px-2 py-1 text-sm',
        index === active ? 'bg-muted' : null,
        option.disabled ? 'opacity-50' : null,
      )}
      onMouseDown={(event) => event.preventDefault()}
      onClick={() => {
        setActive(index);
        if (!option.disabled) dispatch('toggle', { value: option.value });
      }}
    >
      <Icon name="check" className={cn('size-3.5', option.selected ? null : 'invisible')} />
      {option.label}
    </div>
  ));

  return (
    <div ref={root} data-testid="kn-tag-input" className="flex flex-col gap-1">
      <Label id={`${id}-label`} required={ready.required}>
        {ready.label}
      </Label>
      {compact ? (
        <>
          {chipList}
          <Button
            id={`${id}-open`}
            variant="secondary"
            aria-haspopup="dialog"
            aria-labelledby={`${id}-label ${id}-open`}
            disabled={ready.disabled}
            onClick={show}
          >
            {ready.placeholder}
          </Button>
          <Dialog
            open={open}
            onOpenChange={setOpen}
            title={ready.sheetTitle}
            testId="kn-tag-input-sheet"
            className="h-full max-h-dvh"
            footer={<Button onClick={() => setOpen(false)}>{ready.doneLabel}</Button>}
          >
            <input
              type="search"
              aria-label={ready.label}
              value={ready.query}
              placeholder={ready.placeholder}
              className="w-full rounded-md border border-input-border bg-bg px-2 py-1 text-sm"
              onChange={(event) => dispatch('search', { text: event.target.value })}
            />
            <ul className="m-0 flex list-none flex-col gap-1 p-0">
              {ready.options.map((option, index) => (
                <li key={option.value} data-testid="kn-tag-input-option" data-value={option.value}>
                  <label htmlFor={`${id}-check-${index}`} className="flex min-h-11 items-center gap-2 text-sm">
                    <Checkbox
                      id={`${id}-check-${index}`}
                      checked={option.selected}
                      disabled={option.disabled}
                      onCheckedChange={() => dispatch('toggle', { value: option.value })}
                    />
                    {option.label}
                  </label>
                </li>
              ))}
            </ul>
            {ready.maxText === null ? null : <p className="text-muted-fg text-xs">{ready.maxText}</p>}
          </Dialog>
        </>
      ) : (
        <div className="flex flex-wrap items-center gap-1 rounded-md border border-input-border bg-bg p-1">
          {chipList}
          <div className="relative min-w-32 flex-1">
            <input
              ref={input}
              role="combobox"
              aria-labelledby={`${id}-label`}
              aria-expanded={open}
              aria-controls={listbox}
              aria-autocomplete="list"
              {...(open && ready.options[active] !== undefined ? { 'aria-activedescendant': optionId(active) } : {})}
              value={ready.query}
              placeholder={ready.placeholder}
              disabled={ready.disabled}
              className="w-full bg-transparent px-1 py-0.5 text-sm outline-none"
              onChange={(event) => {
                setActive(0);
                setOpen(true);
                dispatch('search', { text: event.target.value });
              }}
              onClick={show}
              onKeyDown={onInputKey}
              onBlur={() => setOpen(false)}
            />
            {open ? (
              <div
                id={listbox}
                role="listbox"
                aria-multiselectable="true"
                aria-labelledby={`${id}-label`}
                className="absolute inset-x-0 top-full z-10 m-0 max-h-60 list-none overflow-auto rounded-md border border-input-border bg-bg p-1 shadow"
              >
                {options}
              </div>
            ) : null}
          </div>
        </div>
      )}
      {!compact && ready.maxText !== null ? <p className="text-muted-fg text-xs">{ready.maxText}</p> : null}
      {ready.help ? <p className="text-muted-fg text-xs">{ready.help}</p> : null}
      {ready.error ? (
        <p role="alert" className="text-danger text-xs">
          {ready.error}
        </p>
      ) : null}
      <Announce text={ready.announce} />
    </div>
  );
}
