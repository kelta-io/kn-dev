// A JSONPath field with suggestions (kn-dev spec p3/13 C9): free text, since any path may be typed
// and the server checks it, with a listbox of the paths the run state will hold that continue what
// was typed. WAI-ARIA 1.2 combobox: Down and Up move, Enter takes the active suggestion, Escape
// closes the list.
import { cn } from '@kn/ui';
import { type ReactNode, useId, useState } from 'react';
import { matching } from './paths.ts';

export interface PathInputProps {
  readonly id: string;
  readonly value: string;
  readonly onChange: (value: string) => void;
  readonly suggestions: readonly string[];
  readonly disabled?: boolean;
  readonly invalid?: boolean;
  readonly describedBy?: string | undefined;
  readonly testId?: string | undefined;
}

const LIMIT = 30;

export function PathInput({
  id,
  value,
  onChange,
  suggestions,
  disabled = false,
  invalid = false,
  describedBy,
  testId,
}: PathInputProps): ReactNode {
  const listId = `${useId()}-paths`;
  const [open, setOpen] = useState(false);
  const [active, setActive] = useState(-1);
  const options = matching(suggestions, value).slice(0, LIMIT);
  const shown = open && options.length > 0;
  const take = (path: string) => {
    onChange(path);
    setActive(-1);
  };
  return (
    <div className="relative">
      <input
        id={id}
        role="combobox"
        aria-autocomplete="list"
        aria-expanded={shown}
        aria-controls={listId}
        aria-activedescendant={shown && active >= 0 ? `${listId}-${active}` : undefined}
        aria-invalid={invalid || undefined}
        aria-describedby={describedBy}
        data-testid={testId}
        autoComplete="off"
        spellCheck={false}
        disabled={disabled}
        value={value}
        className="h-9 w-full rounded-md border border-input-border bg-surface px-3 font-mono text-sm outline-none focus-visible:ring-2 focus-visible:ring-ring disabled:opacity-50"
        onFocus={() => setOpen(true)}
        onBlur={() => setOpen(false)}
        onChange={(event) => {
          onChange(event.target.value);
          setOpen(true);
          setActive(-1);
        }}
        onKeyDown={(event) => {
          if (event.key === 'ArrowDown' && options.length > 0) {
            event.preventDefault();
            setOpen(true);
            setActive((index) => (index + 1) % options.length);
          } else if (event.key === 'ArrowUp' && options.length > 0) {
            event.preventDefault();
            setActive((index) => (index <= 0 ? options.length - 1 : index - 1));
          } else if (event.key === 'Enter' && shown && active >= 0) {
            event.preventDefault();
            take(options[active] as string);
          } else if (event.key === 'Escape' && shown) {
            event.preventDefault();
            event.stopPropagation();
            setOpen(false);
          }
        }}
      />
      {shown ? (
        <div
          id={listId}
          role="listbox"
          className="absolute z-20 mt-1 max-h-56 w-full overflow-auto rounded-md border border-border bg-surface py-1 shadow-md"
        >
          {options.map((path, index) => (
            <div
              key={path}
              id={`${listId}-${index}`}
              role="option"
              aria-selected={index === active}
              tabIndex={-1}
              className={cn('cursor-default px-3 py-1 font-mono text-sm', index === active ? 'bg-accent' : null)}
              onMouseDown={(event) => {
                event.preventDefault();
                take(path);
              }}
            >
              {path}
            </div>
          ))}
        </div>
      ) : null}
    </div>
  );
}
