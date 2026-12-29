/**
 * The filter builder's field (kn-dev spec p8/40 R35): a button showing the chosen field, over the
 * binder's search and rows, without paths, formulas or stored names. The rows come from its
 * options, so a record list model's builder and the served definition's draw the same control. The
 * search box and the tree load when it first opens.
 */
import type { CollectionSchemaField } from '@kn/sdk';
import { Icon, Skeleton, useT } from '@kn/ui';
import { lazy, type ReactNode, Suspense, useMemo, useState } from 'react';
import { BinderPopover } from '../field-binder/BinderPopover.tsx';
import type { Accept } from '../field-binder/model.ts';

const FieldPicker = lazy(async () => ({ default: (await import('../field-binder/FieldPicker.tsx')).FieldPicker }));

export interface FieldSelectOption {
  readonly value: string;
  readonly label: string;
  /** Its `field-types` key, where the caller knows it. */
  readonly type?: string | undefined;
}

/** The options are the whole definition: this name is never read. */
const OPTIONS = '';
const OWN_FIELDS: Accept = { hops: 0 };

export function FieldSelect({
  id,
  label,
  options,
  value,
  onChange,
  names = false,
  testId,
}: {
  readonly id: string;
  readonly label: string;
  readonly options: readonly FieldSelectOption[];
  readonly value: string;
  readonly onChange: (value: string) => void;
  /** Setup shows the stored names too. */
  readonly names?: boolean | undefined;
  readonly testId: string;
}): ReactNode {
  const t = useT();
  const [open, setOpen] = useState(false);
  const fields = useMemo(
    () =>
      options.map(
        (option): CollectionSchemaField => ({
          name: option.value,
          displayName: option.label,
          type: option.type ?? '',
          required: false,
          unique: false,
          immutable: false,
          isRelationship: false,
          description: null,
          systemMaintained: false,
        }),
      ),
    [options],
  );
  const chosen = options.find((option) => option.value === value);
  // A name the list does not offer stays as it is stored (R8).
  const text = value === '' ? t('blocks.filterBuilder.chooseField') : (chosen?.label ?? value);
  return (
    <BinderPopover
      label={t('blocks.fieldBinder.title')}
      open={open}
      onOpenChange={setOpen}
      trigger={(toggle) => (
        <button
          type="button"
          id={id}
          aria-label={`${label}, ${text}`}
          title={names && value !== '' ? value : undefined}
          data-testid={testId}
          data-value={value}
          className="flex h-[var(--kn-control-height)] min-w-40 max-w-64 items-center gap-2 rounded-md border border-input-border bg-surface px-2.5 text-start text-sm hover:border-fg/60 disabled:opacity-50"
          onClick={toggle}
        >
          <span className={value === '' ? 'min-w-0 truncate text-muted-fg' : 'min-w-0 truncate'}>{text}</span>
          <Icon name="chevron-down" size="sm" className="ms-auto text-muted-fg" />
        </button>
      )}
    >
      <Suspense fallback={<Skeleton className="h-60 w-full" />}>
        <FieldPicker
          collection={OPTIONS}
          fields={fields}
          accept={OWN_FIELDS}
          names={names}
          onPick={(name) => {
            setOpen(false);
            onChange(name);
          }}
        />
      </Suspense>
    </BinderPopover>
  );
}
