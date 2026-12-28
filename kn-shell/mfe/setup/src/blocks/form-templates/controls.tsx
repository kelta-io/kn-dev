// Small controls of the form template editor (kn-dev spec p6/17 R37).
import { Button, Icon, Input, NativeSelect, useT } from '@kn/ui';
import { type ReactNode, useState } from 'react';
import { useEditor } from '../documents/editors.tsx';
import { Labeled } from '../documents/labels.tsx';
import type { Json, Path } from '../documents/model.ts';
import { BORDERS, onPage, type PageSize, type Place, textOf } from './model.ts';

/** A number that is always set: an empty or invalid text changes nothing and goes on blur. */
function PointInput({
  label,
  value,
  min,
  max,
  onChange,
  testId,
}: {
  readonly label: string;
  readonly value: number;
  readonly min: number;
  readonly max?: number | undefined;
  readonly onChange: (value: number) => void;
  readonly testId?: string;
}): ReactNode {
  const [typed, setTyped] = useState<string | null>(null);
  return (
    <Labeled label={label}>
      <Input
        type="number"
        step="any"
        min={min}
        max={max}
        value={typed ?? String(value)}
        onChange={(event) => {
          const raw = event.target.value;
          setTyped(raw);
          const next = Number(raw);
          if (raw.trim() !== '' && Number.isFinite(next) && next >= min) onChange(next);
        }}
        onBlur={() => setTyped(null)}
        testId={testId}
      />
    </Labeled>
  );
}

/** A box as numbers: page, position, size and border. */
export function PlaceFields({
  place,
  sizes,
  onChange,
}: {
  readonly place: Place;
  readonly sizes: readonly PageSize[];
  readonly onChange: (place: Place) => void;
}): ReactNode {
  const t = useT();
  const size = (page: number) => sizes.find((entry) => entry.number === page);
  const set = (part: Partial<Place>) => {
    const next = { ...place, ...part };
    onChange(onPage(next, size(next.page)));
  };
  return (
    <div className="grid grid-cols-3 gap-2" data-testid="form-editor-place">
      <PointInput
        label={t('setup.forms.pageNumber')}
        value={place.page}
        min={1}
        max={sizes.length || undefined}
        onChange={(page) => {
          if (Number.isInteger(page) && (sizes.length === 0 || page <= sizes.length)) set({ page });
        }}
      />
      <PointInput
        label={t('setup.forms.x')}
        value={place.x}
        min={0}
        onChange={(x) => set({ x })}
        testId="form-editor-x"
      />
      <PointInput label={t('setup.forms.y')} value={place.y} min={0} onChange={(y) => set({ y })} />
      <PointInput label={t('setup.documents.width')} value={place.width} min={1} onChange={(width) => set({ width })} />
      <PointInput
        label={t('setup.documents.height')}
        value={place.height}
        min={1}
        onChange={(height) => set({ height })}
      />
      <Labeled label={t('setup.forms.border')}>
        <NativeSelect value={place.border ?? 'none'} onChange={(event) => set({ border: event.target.value })}>
          {BORDERS.map((border) => (
            <option key={border} value={border}>
              {t(`setup.forms.border.${border}`)}
            </option>
          ))}
        </NativeSelect>
      </Labeled>
    </div>
  );
}

/** A text member that an empty input removes, or sets to null when the save must clear it. */
export function TextMember({
  label,
  path,
  value,
  empty,
  type = 'text',
  maxLength,
  upper = false,
}: {
  readonly label: string;
  readonly path: Path;
  readonly value: Json | undefined;
  readonly empty?: null | undefined;
  readonly type?: 'text' | 'date';
  readonly maxLength?: number;
  readonly upper?: boolean;
}): ReactNode {
  const { update } = useEditor();
  return (
    <Labeled label={label}>
      <Input
        type={type}
        value={textOf(value)}
        maxLength={maxLength}
        onChange={(event) => {
          const next = upper ? event.target.value.toUpperCase() : event.target.value;
          update(path, next === '' ? empty : next);
        }}
      />
    </Labeled>
  );
}

export function RemoveButton({ label, onClick }: { readonly label: string; readonly onClick: () => void }): ReactNode {
  return (
    <Button variant="ghost" size="icon" aria-label={label} onClick={onClick}>
      <Icon name="x" />
    </Button>
  );
}
