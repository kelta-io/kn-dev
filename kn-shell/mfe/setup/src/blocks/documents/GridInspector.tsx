// The grid tools of the document template editor (kn-dev spec p6/18 R23): a map of the grid's
// cells to select in, and the tools for what is selected: rows, columns, merge and split,
// borders, fill, padding, alignment, text and sizes. The map is one tab stop: the arrow keys move
// in it and Shift extends, so everything works by keyboard. A cell's blocks are edited on the canvas.
import { Button, Input, NativeSelect, useT } from '@kn/ui';
import { type KeyboardEvent, type ReactNode, useRef, useState } from 'react';
import { NumberInput, useEditor } from './editors.tsx';
import {
  type Area,
  BORDER_PRESETS,
  cellsIn,
  columnsOf,
  insertColumn,
  insertRow,
  MAX_COLUMNS,
  MAX_ROWS,
  mergeCells,
  type Placed,
  placedCells,
  removeColumns,
  removeRows,
  rowsOf,
  SIDES,
  setBorders,
  setCells,
  setHeight,
  setPadding,
  setWidth,
  shared,
  splitCells,
  wholeCells,
} from './grid.ts';
import { Labeled } from './labels.tsx';
import { isObject, type Json, type JsonObject, type Path } from './model.ts';

interface Spot {
  readonly x: number;
  readonly y: number;
}

const ARROWS: Readonly<Record<string, Spot>> = {
  ArrowUp: { x: 0, y: -1 },
  ArrowDown: { x: 0, y: 1 },
  ArrowLeft: { x: -1, y: 0 },
  ArrowRight: { x: 1, y: 0 },
};

const covers = (p: Placed, { x, y }: Spot): boolean => p.x <= x && x < p.x + p.across && p.y <= y && y < p.y + p.down;

/** The map: a click or an arrow key selects a cell, with Shift every cell up to it. */
function CellMap({
  grid,
  area,
  focus,
  onSelect,
}: {
  readonly grid: JsonObject;
  readonly area: Area;
  readonly focus: Spot;
  readonly onSelect: (to: Spot, extend: boolean) => void;
}): ReactNode {
  const t = useT();
  const map = useRef<HTMLDivElement>(null);
  const placed = placedCells(grid);
  const selected = new Set(cellsIn(grid, area).map((p) => `${p.x},${p.y}`));
  const here = placed.find((p) => covers(p, focus)) ?? placed[0];
  const onKeyDown = (event: KeyboardEvent) => {
    const step = ARROWS[event.key];
    if (step === undefined || here === undefined) return;
    event.preventDefault();
    // Past the whole cell, so a spanning cell is one step.
    const to = {
      x: step.x > 0 ? here.x + here.across : step.x < 0 ? here.x - 1 : focus.x,
      y: step.y > 0 ? here.y + here.down : step.y < 0 ? here.y - 1 : focus.y,
    };
    const next = placed.find((p) => covers(p, to));
    if (next === undefined) return;
    onSelect(to, event.shiftKey);
    map.current?.querySelector<HTMLElement>(`[data-cell="${next.x},${next.y}"]`)?.focus();
  };
  return (
    // biome-ignore lint/a11y/useSemanticElements: the cells are buttons placed by CSS grid; a table would collapse a row whose cells all span from above.
    <div
      ref={map}
      role="grid"
      aria-label={t('setup.documents.grid.map')}
      aria-multiselectable="true"
      aria-rowcount={rowsOf(grid).length}
      aria-colcount={columnsOf(grid).length}
      className="grid max-h-64 gap-px overflow-auto rounded border border-border bg-border"
      style={{ gridTemplateColumns: `repeat(${columnsOf(grid).length}, minmax(1.25rem, 1fr))` }}
      onKeyDown={onKeyDown}
      data-testid="grid-editor-map"
    >
      {rowsOf(grid).map((_, y) => (
        // biome-ignore lint/a11y/useSemanticElements: a row of the map above.
        // biome-ignore lint/a11y/useFocusableInteractive: the cells take the focus, one at a time.
        <div key={y} role="row" className="contents">
          {placed
            .filter((p) => p.y === y)
            .map((p) => {
              const on = selected.has(`${p.x},${p.y}`);
              return (
                // biome-ignore lint/a11y/useSemanticElements: a cell of the map above.
                <button
                  key={p.x}
                  type="button"
                  role="gridcell"
                  aria-selected={on}
                  aria-label={t('setup.documents.grid.cell', { row: p.y + 1, column: p.x + 1 })}
                  aria-colindex={p.x + 1}
                  aria-rowindex={p.y + 1}
                  aria-colspan={p.across}
                  aria-rowspan={p.down}
                  tabIndex={p === here ? 0 : -1}
                  className={`min-h-6 ${on ? 'bg-primary' : 'bg-surface'}`}
                  style={{
                    gridColumn: `${p.x + 1} / span ${p.across}`,
                    gridRow: `${p.y + 1} / span ${p.down}`,
                  }}
                  onClick={(event) => onSelect({ x: p.x, y: p.y }, event.shiftKey)}
                  data-cell={`${p.x},${p.y}`}
                />
              );
            })}
        </div>
      ))}
    </div>
  );
}

/** The value `values` share, else `undefined`. */
function common(values: readonly (Json | undefined)[]): Json | undefined {
  const [first] = values;
  return values.every((value) => JSON.stringify(value) === JSON.stringify(first)) ? first : undefined;
}

const VERTICAL = ['top', 'middle', 'bottom'] as const;
const HORIZONTAL = ['start', 'center', 'end'] as const;

/** A choice of the selected cells; empty when they differ or name none. */
function CellChoice({
  label,
  value,
  options,
  onChange,
}: {
  readonly label: string;
  readonly value: Json | undefined;
  readonly options: readonly { readonly value: string; readonly label: string }[];
  readonly onChange: (value: string | undefined) => void;
}): ReactNode {
  const t = useT();
  return (
    <Labeled label={label}>
      <NativeSelect
        value={typeof value === 'string' ? value : ''}
        onChange={(event) => onChange(event.target.value === '' ? undefined : event.target.value)}
      >
        <option value="">{t('setup.documents.formatDefault')}</option>
        {options.map((option) => (
          <option key={option.value} value={option.value}>
            {option.label}
          </option>
        ))}
      </NativeSelect>
    </Labeled>
  );
}

export function GridInspector({ block, path }: { readonly block: JsonObject; readonly path: Path }): ReactNode {
  const t = useT();
  const { update } = useEditor();
  const [anchor, setAnchor] = useState<Spot>({ x: 0, y: 0 });
  const [focus, setFocus] = useState<Spot>({ x: 0, y: 0 });
  const [border, setBorder] = useState<JsonObject>({ width: 0.5 });
  const area = wholeCells(block, {
    left: Math.min(anchor.x, focus.x),
    top: Math.min(anchor.y, focus.y),
    right: Math.max(anchor.x, focus.x),
    bottom: Math.max(anchor.y, focus.y),
  });
  const cells = cellsIn(block, area);
  const columns = columnsOf(block);
  const rows = rowsOf(block);
  const write = (next: JsonObject) => update(path, next);
  const select = (to: Spot, extend: boolean) => {
    setFocus(to);
    if (!extend) setAnchor(to);
  };
  const to = (spot: Spot) => {
    setAnchor(spot);
    setFocus(spot);
  };
  const set = (member: string, value: Json | undefined) => write(setCells(block, area, member, value));
  const read = (member: string) => shared(block, area, (cell) => cell[member]);

  const width = common(columns.slice(area.left, area.right + 1));
  const unit = isObject(width) ? ('mm' in width ? 'mm' : 'fr') : '';
  const height = common(
    rows.slice(area.top, area.bottom + 1).map((row) => (isObject(row) ? (row.height ?? null) : null)),
  );
  const kind = height === null ? 'auto' : isObject(height) ? ('min' in height ? 'min' : 'exact') : '';
  const fill = shared(block, area, (cell) => (isObject(cell.fill) ? cell.fill.color : undefined));
  return (
    <div className="flex flex-col gap-3" data-testid="grid-editor">
      <CellMap grid={block} area={area} focus={focus} onSelect={select} />
      <p className="text-muted-fg text-xs">{t('setup.documents.grid.hint')}</p>
      <div className="flex flex-wrap gap-1" role="toolbar" aria-label={t('setup.documents.grid.tools')}>
        <Button
          variant="secondary"
          size="sm"
          disabled={cells.length < 2}
          onClick={() => {
            write(mergeCells(block, area));
            to({ x: area.left, y: area.top });
          }}
        >
          {t('setup.documents.grid.merge')}
        </Button>
        <Button
          variant="secondary"
          size="sm"
          disabled={cells.every((p) => p.across === 1 && p.down === 1)}
          onClick={() => write(splitCells(block, area))}
        >
          {t('setup.documents.grid.split')}
        </Button>
        <Button
          variant="ghost"
          size="sm"
          disabled={rows.length >= MAX_ROWS}
          onClick={() => {
            write(insertRow(block, area.top));
            to({ x: area.left, y: area.top });
          }}
        >
          {t('setup.documents.grid.rowAbove')}
        </Button>
        <Button
          variant="ghost"
          size="sm"
          disabled={rows.length >= MAX_ROWS}
          onClick={() => {
            write(insertRow(block, area.bottom + 1));
            to({ x: area.left, y: area.bottom + 1 });
          }}
        >
          {t('setup.documents.grid.rowBelow')}
        </Button>
        <Button
          variant="ghost"
          size="sm"
          disabled={area.bottom - area.top + 1 >= rows.length}
          onClick={() => {
            write(removeRows(block, area));
            to({ x: area.left, y: Math.max(0, area.top - 1) });
          }}
        >
          {t('setup.documents.grid.removeRows')}
        </Button>
        <Button
          variant="ghost"
          size="sm"
          disabled={columns.length >= MAX_COLUMNS}
          onClick={() => {
            write(insertColumn(block, area.left));
            to({ x: area.left, y: area.top });
          }}
        >
          {t('setup.documents.grid.columnBefore')}
        </Button>
        <Button
          variant="ghost"
          size="sm"
          disabled={columns.length >= MAX_COLUMNS}
          onClick={() => {
            write(insertColumn(block, area.right + 1));
            to({ x: area.right + 1, y: area.top });
          }}
        >
          {t('setup.documents.grid.columnAfter')}
        </Button>
        <Button
          variant="ghost"
          size="sm"
          disabled={area.right - area.left + 1 >= columns.length}
          onClick={() => {
            write(removeColumns(block, area));
            to({ x: Math.max(0, area.left - 1), y: area.top });
          }}
        >
          {t('setup.documents.grid.removeColumns')}
        </Button>
      </div>
      <div className="flex flex-wrap gap-2">
        <Labeled label={t('setup.documents.grid.columnWidth')}>
          <NativeSelect
            value={unit}
            onChange={(event) => write(setWidth(block, area, event.target.value === 'mm' ? { mm: 30 } : { fr: 1 }))}
          >
            {unit === '' ? <option value="">{t('setup.documents.grid.mixed')}</option> : null}
            <option value="fr">{t('setup.documents.grid.share')}</option>
            <option value="mm">{t('setup.documents.mm')}</option>
          </NativeSelect>
        </Labeled>
        {isObject(width) ? (
          <NumberInput
            label={t('setup.documents.width')}
            value={width[unit]}
            min={0.1}
            max={unit === 'mm' ? 1000 : 100}
            onChange={(next) => write(setWidth(block, area, { [unit]: next ?? 1 }))}
          />
        ) : null}
        <Labeled label={t('setup.documents.grid.rowHeight')}>
          <NativeSelect
            value={kind}
            onChange={(event) => {
              const next = event.target.value;
              write(setHeight(block, area, next === 'auto' ? undefined : { [next]: 10 }));
            }}
          >
            {kind === '' ? <option value="">{t('setup.documents.grid.mixed')}</option> : null}
            <option value="auto">{t('setup.documents.grid.auto')}</option>
            <option value="min">{t('setup.documents.grid.min')}</option>
            <option value="exact">{t('setup.documents.grid.exact')}</option>
          </NativeSelect>
        </Labeled>
        {isObject(height) ? (
          <NumberInput
            label={t('setup.documents.heightMm')}
            value={height[kind]}
            min={0.1}
            max={1000}
            onChange={(next) => write(setHeight(block, area, { [kind]: next ?? 1 }))}
          />
        ) : null}
      </div>
      <fieldset className="flex flex-col gap-2 rounded border border-border p-2">
        <legend className="px-1 text-muted-fg text-xs">{t('setup.documents.grid.borders')}</legend>
        <div className="flex flex-wrap gap-2">
          <NumberInput
            label={t('setup.documents.grid.borderWidth')}
            value={border.width}
            min={0.25}
            max={6}
            step={0.25}
            onChange={(next) => setBorder({ ...border, width: next ?? 0.5 })}
          />
          <Labeled label={t('setup.documents.color')}>
            <Input
              value={typeof border.color === 'string' ? border.color : ''}
              placeholder={t('setup.documents.colorExample')}
              onChange={(event) => {
                const { color: _old, ...rest } = border;
                setBorder(event.target.value === '' ? rest : { ...rest, color: event.target.value });
              }}
            />
          </Labeled>
        </div>
        <div className="flex flex-wrap gap-1">
          {BORDER_PRESETS.map((preset) => (
            <Button
              key={preset}
              variant="secondary"
              size="sm"
              onClick={() => write(setBorders(block, area, preset, border))}
            >
              {t(`setup.documents.grid.border.${preset}`)}
            </Button>
          ))}
        </div>
      </fieldset>
      <div className="flex flex-wrap gap-2">
        <Labeled label={t('setup.documents.grid.fill')}>
          <Input
            value={typeof fill === 'string' ? fill : ''}
            placeholder={t('setup.documents.colorExample')}
            onChange={(event) => set('fill', event.target.value === '' ? undefined : { color: event.target.value })}
          />
        </Labeled>
        <CellChoice
          label={t('setup.documents.align')}
          value={read('align')}
          options={HORIZONTAL.map((align) => ({ value: align, label: t(`setup.documents.align.${align}`) }))}
          onChange={(next) => set('align', next)}
        />
        <CellChoice
          label={t('setup.documents.grid.verticalAlign')}
          value={read('verticalAlign')}
          options={VERTICAL.map((align) => ({ value: align, label: t(`setup.documents.grid.vertical.${align}`) }))}
          onChange={(next) => set('verticalAlign', next)}
        />
      </div>
      <div className="flex flex-wrap gap-2">
        {SIDES.map((side) => (
          <NumberInput
            key={side}
            label={t(`setup.documents.grid.padding.${side}`)}
            value={shared(block, area, (cell) => (isObject(cell.padding) ? cell.padding[side] : undefined))}
            min={0}
            max={50}
            onChange={(next) => write(setPadding(block, area, side, next))}
          />
        ))}
      </div>
      <div className="flex flex-wrap gap-2">
        <NumberInput
          label={t('setup.documents.textSize')}
          value={read('size')}
          min={4}
          max={72}
          onChange={(next) => set('size', next)}
        />
        <NumberInput
          label={t('setup.documents.grid.lineHeight')}
          value={read('lineHeight')}
          min={1}
          max={2}
          step={0.05}
          onChange={(next) => set('lineHeight', next)}
        />
        <NumberInput
          label={t('setup.documents.grid.spacing')}
          value={read('spacing')}
          min={0}
          max={50}
          onChange={(next) => set('spacing', next)}
        />
      </div>
    </div>
  );
}
