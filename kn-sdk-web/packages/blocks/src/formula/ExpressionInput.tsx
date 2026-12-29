/**
 * The expression's text box (kn-dev spec p8/40 R18, R19): each problem underlined where the server
 * places it, and completion of the field, path and function names typed. `insertion` puts text at
 * the cursor for the field tree and the function list.
 */
import { cn, type FieldAria, Icon, Popover, Textarea, useT } from '@kn/ui';
import {
  type KeyboardEvent,
  type ReactNode,
  type Ref,
  useImperativeHandle,
  useLayoutEffect,
  useRef,
  useState,
} from 'react';
import { type Accept, type Definitions, searchRows, segmentsLabel, wordAt } from '../field-binder/model.ts';
import { fieldLabel } from '../fields.ts';
import { type FormulaFunction, signatureOf } from './functions.ts';

export interface ExpressionHandle {
  /** Inserts a name or path at the cursor, over the selection. */
  insert(text: string): void;
  /** Inserts a call with the cursor in its first argument. */
  insertFunction(entry: FormulaFunction): void;
  /** Focuses the character at a UTF-16 position. */
  select(position: number): void;
}

interface Suggestion {
  readonly key: string;
  /** What replaces the word. */
  readonly text: string;
  readonly label: string;
  readonly detail: string;
  readonly entry?: FormulaFunction;
}

const MOST = 8;

/** The part of `value` a problem at `position` covers: the name there, else one character. */
function spanAt(value: string, position: number): { readonly start: number; readonly end: number } {
  const word = /^[A-Za-z0-9_.]+/.exec(value.slice(position))?.[0].length ?? 1;
  return { start: position, end: position + word };
}

export function ExpressionInput({
  id,
  aria,
  value,
  onChange,
  problems,
  functions,
  root,
  definitions,
  accept,
  onNeeds,
  onUse,
  disabled,
  invalid,
  describedBy,
  handle,
}: {
  readonly id: string;
  readonly aria: FieldAria;
  readonly value: string;
  readonly onChange: (value: string) => void;
  /** Where the server found problems. */
  readonly problems: readonly number[];
  readonly functions: readonly FormulaFunction[];
  readonly root: string;
  readonly definitions: Definitions;
  readonly accept: Accept;
  /** Definitions a typed path enters. */
  readonly onNeeds: (names: readonly string[]) => void;
  /** The person starts to work in the box: names are read from here on. */
  readonly onUse: () => void;
  readonly disabled: boolean;
  readonly invalid: boolean;
  readonly describedBy: string | undefined;
  readonly handle: Ref<ExpressionHandle>;
}): ReactNode {
  const t = useT();
  const box = useRef<HTMLTextAreaElement>(null);
  const backdrop = useRef<HTMLDivElement>(null);
  /** The selection to restore once the inserted text is in the box. */
  const after = useRef<number | null>(null);
  const [cursor, setCursor] = useState<number | null>(null);
  const [active, setActive] = useState(0);

  // biome-ignore lint/correctness/useExhaustiveDependencies: runs when the inserted text arrives
  useLayoutEffect(() => {
    if (after.current === null) return;
    box.current?.focus();
    box.current?.setSelectionRange(after.current, after.current);
    after.current = null;
  }, [value]);

  const replace = (start: number, end: number, text: string, place = text.length): void => {
    after.current = start + place;
    setCursor(null);
    onChange(value.slice(0, start) + text + value.slice(end));
  };
  const call = (entry: FormulaFunction) => ({
    text: `${entry.name}()`,
    place: entry.name.length + (entry.arguments.length === 0 ? 2 : 1),
  });
  useImperativeHandle(handle, () => {
    const at = (): readonly [number, number] => [
      box.current?.selectionStart ?? value.length,
      box.current?.selectionEnd ?? value.length,
    ];
    return {
      insert: (text) => replace(...at(), text),
      insertFunction: (entry) => {
        const { text, place } = call(entry);
        replace(...at(), text, place);
      },
      select: (position) => {
        box.current?.focus();
        box.current?.setSelectionRange(position, position + 1);
      },
    };
  });

  const typed = cursor === null ? null : wordAt(value, cursor);
  const search = typed === null ? null : searchRows(typed.word, root, definitions, accept);
  const missing = (search?.needs ?? []).filter((name) => !definitions.has(name));
  // Only a typed path reads a definition here: a plain word does not read every target.
  if (typed?.word.includes('.') && missing.length > 0) queueMicrotask(() => onNeeds(missing));
  const wanted = typed?.word.toLowerCase() ?? '';
  const suggestions: readonly Suggestion[] =
    search === null
      ? []
      : [
          ...search.rows
            .filter((row) => row.reason === null)
            .map((row) => ({
              key: row.path,
              text: row.path,
              label: row.segments.length > 1 ? segmentsLabel(row.segments) : fieldLabel(row.field),
              detail: row.path,
            })),
          ...(wanted.includes('.') ? [] : functions)
            .filter((entry) => entry.name.toLowerCase().startsWith(wanted))
            .map((entry) => ({
              key: `${entry.name}()`,
              text: call(entry).text,
              label: signatureOf(entry),
              detail: t(entry.messageKey),
              entry,
            })),
        ].slice(0, MOST);
  // A name typed to its end needs no list.
  const open = suggestions.length > 0 && !suggestions.some((suggestion) => suggestion.text === typed?.word);
  const chosen = Math.min(active, suggestions.length - 1);
  const accepted = (suggestion: Suggestion | undefined): void => {
    if (suggestion === undefined || typed === null) return;
    replace(
      typed.start,
      typed.start + typed.word.length,
      suggestion.text,
      suggestion.entry === undefined ? undefined : call(suggestion.entry).place,
    );
  };

  function onKeyDown(event: KeyboardEvent<HTMLTextAreaElement>): void {
    if (!open || event.nativeEvent.isComposing) return;
    switch (event.key) {
      case 'ArrowDown':
        event.preventDefault();
        setActive(Math.min(suggestions.length - 1, chosen + 1));
        break;
      case 'ArrowUp':
        event.preventDefault();
        setActive(Math.max(0, chosen - 1));
        break;
      case 'Tab':
      case 'Enter':
        if (event.shiftKey) break;
        event.preventDefault();
        accepted(suggestions[chosen]);
        break;
      default:
        break;
    }
  }

  const spans = [...problems]
    .sort((a, b) => a - b)
    .map((position) => spanAt(value, position))
    .filter((span, index, all) => index === 0 || span.start >= (all[index - 1]?.end ?? 0));
  const text = 'min-h-32 w-full whitespace-pre-wrap break-words px-2.5 py-1 font-mono text-sm';
  return (
    <Popover
      anchor
      open={open}
      onOpenChange={(next) => {
        if (!next) setCursor(null);
      }}
      label={t('blocks.fieldBinder.suggestions')}
      testId="formula-suggestions"
      className="w-[min(28rem,calc(100vw-2rem))] p-1"
      trigger={
        <div className="relative">
          <Textarea
            {...aria}
            ref={box}
            testId="formula-expression"
            className="min-h-32 font-mono"
            value={value}
            disabled={disabled}
            spellCheck={false}
            autoCapitalize="none"
            aria-autocomplete="list"
            aria-controls={open ? `${id}-suggestions` : undefined}
            aria-activedescendant={open ? `${id}-suggestion-${chosen}` : undefined}
            aria-invalid={invalid || undefined}
            aria-describedby={describedBy}
            onFocus={onUse}
            onBlur={() => setCursor(null)}
            onKeyDown={onKeyDown}
            onScroll={(event) => {
              if (backdrop.current !== null) backdrop.current.scrollTop = event.currentTarget.scrollTop;
            }}
            onChange={(event) => {
              setCursor(event.target.selectionStart);
              setActive(0);
              onChange(event.target.value);
            }}
          />
          {spans.length === 0 ? null : (
            <div
              ref={backdrop}
              aria-hidden="true"
              data-testid="formula-problems"
              className={cn(text, 'pointer-events-none absolute inset-0 overflow-hidden border border-transparent')}
              style={{ color: 'transparent' }}
            >
              {spans.map(({ start, end }, index) => (
                <span key={start}>
                  {value.slice(spans[index - 1]?.end ?? 0, start)}
                  <span className="underline decoration-2 decoration-danger decoration-wavy underline-offset-4">
                    {/* At the end of the text a problem has no character of its own. */}
                    {value.slice(start, end) || '\u00a0'}
                  </span>
                </span>
              ))}
            </div>
          )}
        </div>
      }
    >
      <div id={`${id}-suggestions`} role="listbox" aria-label={t('blocks.fieldBinder.suggestions')}>
        {suggestions.map((suggestion, index) => (
          // biome-ignore lint/a11y/useKeyWithClickEvents: the text box holds focus and handles every key
          <div
            key={suggestion.key}
            id={`${id}-suggestion-${index}`}
            role="option"
            tabIndex={-1}
            aria-selected={index === chosen}
            className={cn(
              'flex cursor-default items-center gap-2 rounded-sm px-2 py-1.5 text-sm',
              index === chosen ? 'bg-accent' : 'hover:bg-accent',
            )}
            onMouseDown={(event) => event.preventDefault()}
            onClick={() => accepted(suggestion)}
          >
            <Icon name={suggestion.entry === undefined ? 'type' : 'square-function'} className="text-muted-fg" />
            <span className="min-w-0 truncate">{suggestion.label}</span>
            <span className="ms-auto min-w-0 truncate ps-2 text-muted-fg text-xs">{suggestion.detail}</span>
          </div>
        ))}
      </div>
    </Popover>
  );
}
