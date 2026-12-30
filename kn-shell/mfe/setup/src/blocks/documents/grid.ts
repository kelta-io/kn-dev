// The grid tools' pure rules (kn-dev spec p6/18 R1, R2, R4, R23). A grid is stored as rows of
// cells that take the first free column; every change here reads the cells into their places,
// changes those, and writes the rows back, so a result always covers its columns exactly.
import { isObject, type Json, type JsonObject } from './model.ts';

export const MAX_COLUMNS = 24;
export const MAX_ROWS = 500;

export const SIDES = ['top', 'right', 'bottom', 'left'] as const;
export type Side = (typeof SIDES)[number];
const OPPOSITE = { top: 'bottom', right: 'left', bottom: 'top', left: 'right' } as const;

export const BORDER_PRESETS = ['none', 'all', 'outside', 'bottom'] as const;
export type BorderPreset = (typeof BORDER_PRESETS)[number];

/** A cell in its place: `x`, `y` and the columns and rows it covers. */
export interface Placed {
  readonly x: number;
  readonly y: number;
  readonly across: number;
  readonly down: number;
  readonly cell: JsonObject;
  /** Its stored place: `rows/<row>/cells/<index>`. */
  readonly row: number;
  readonly index: number;
}

/** A block of places: `right` and `bottom` are inside it. */
export interface Area {
  readonly left: number;
  readonly top: number;
  readonly right: number;
  readonly bottom: number;
}

const listOf = (value: Json | undefined): readonly Json[] => (Array.isArray(value) ? (value as readonly Json[]) : []);
const blank = (): JsonObject => ({ blocks: [] });

export const columnsOf = (grid: JsonObject): readonly Json[] => listOf(grid.columns);
export const rowsOf = (grid: JsonObject): readonly Json[] => listOf(grid.rows);

/** The cells in their places. A cell that does not fit (a stored grid the server would refuse) is cut to what does. */
export function placedCells(grid: JsonObject): readonly Placed[] {
  const columns = columnsOf(grid).length;
  const rows = rowsOf(grid);
  const taken = rows.map(() => new Array<boolean>(columns).fill(false));
  const placed: Placed[] = [];
  rows.forEach((row, y) => {
    listOf(isObject(row) ? row.cells : undefined).forEach((stored, index) => {
      const cell = isObject(stored) ? stored : blank();
      const x = taken[y]?.indexOf(false) ?? -1;
      if (x === -1) return;
      let across = 1;
      while (across < (Number(cell.colSpan) || 1) && taken[y]?.[x + across] === false) across += 1;
      const down = Math.min(Number(cell.rowSpan) || 1, rows.length - y);
      for (let r = y; r < y + down; r += 1) taken[r]?.fill(true, x, x + across);
      placed.push({ x, y, across, down, cell, row: y, index });
    });
  });
  return placed;
}

type Place = Pick<Placed, 'x' | 'y' | 'across' | 'down' | 'cell'>;

/** `grid` with these columns, rows and cells; a place no cell covers gets an empty one. */
function written(
  grid: JsonObject,
  columns: readonly Json[],
  rows: readonly Json[],
  places: readonly Place[],
): JsonObject {
  const at = new Map<string, Place>();
  const taken = new Set<string>();
  for (const place of places) {
    at.set(`${place.x},${place.y}`, place);
    for (let y = place.y; y < place.y + place.down; y += 1) {
      for (let x = place.x; x < place.x + place.across; x += 1) taken.add(`${x},${y}`);
    }
  }
  return {
    ...grid,
    columns,
    rows: rows.map((row, y) => {
      const cells: Json[] = [];
      for (let x = 0; x < columns.length; x += 1) {
        const place = at.get(`${x},${y}`);
        if (place === undefined) {
          if (!taken.has(`${x},${y}`)) cells.push(blank());
          continue;
        }
        const { colSpan: _across, rowSpan: _down, ...rest } = place.cell;
        cells.push({
          ...rest,
          ...(place.across > 1 ? { colSpan: place.across } : {}),
          ...(place.down > 1 ? { rowSpan: place.down } : {}),
        });
      }
      return { ...(isObject(row) ? row : {}), cells };
    }),
  };
}

const inside = (place: Place, area: Area): boolean =>
  place.x <= area.right &&
  place.x + place.across - 1 >= area.left &&
  place.y <= area.bottom &&
  place.y + place.down - 1 >= area.top;

/** `area`, held to the grid and grown until no cell lies half in it. */
export function wholeCells(grid: JsonObject, area: Area): Area {
  const placed = placedCells(grid);
  const last = { x: Math.max(columnsOf(grid).length - 1, 0), y: Math.max(rowsOf(grid).length - 1, 0) };
  let now: Area = {
    left: Math.min(area.left, last.x),
    top: Math.min(area.top, last.y),
    right: Math.min(area.right, last.x),
    bottom: Math.min(area.bottom, last.y),
  };
  for (;;) {
    const cells = placed.filter((place) => inside(place, now));
    const next: Area = {
      left: Math.min(now.left, ...cells.map((c) => c.x)),
      top: Math.min(now.top, ...cells.map((c) => c.y)),
      right: Math.max(now.right, ...cells.map((c) => c.x + c.across - 1)),
      bottom: Math.max(now.bottom, ...cells.map((c) => c.y + c.down - 1)),
    };
    if (next.left === now.left && next.top === now.top && next.right === now.right && next.bottom === now.bottom) {
      return now;
    }
    now = next;
  }
}

export const cellsIn = (grid: JsonObject, area: Area): readonly Placed[] =>
  placedCells(grid).filter((place) => inside(place, area));

/** An empty column before column `at` (the grid's width adds one at the end). A cell across that edge grows. */
export function insertColumn(grid: JsonObject, at: number): JsonObject {
  const columns = [...columnsOf(grid)];
  if (columns.length >= MAX_COLUMNS) return grid;
  columns.splice(at, 0, { fr: 1 });
  const places = placedCells(grid).map((p) =>
    p.x >= at ? { ...p, x: p.x + 1 } : p.x + p.across > at ? { ...p, across: p.across + 1 } : p,
  );
  return written(grid, columns, rowsOf(grid), places);
}

/** An empty row before row `at`. */
export function insertRow(grid: JsonObject, at: number): JsonObject {
  const rows = [...rowsOf(grid)];
  if (rows.length >= MAX_ROWS) return grid;
  rows.splice(at, 0, { cells: [] });
  const places = placedCells(grid).map((p) =>
    p.y >= at ? { ...p, y: p.y + 1 } : p.y + p.down > at ? { ...p, down: p.down + 1 } : p,
  );
  return written(grid, columnsOf(grid), rows, places);
}

/** What is left of `length` places from `start` once `from` to `to` are gone. */
function cut(start: number, length: number, from: number, to: number): readonly [number, number] {
  const before = Math.max(0, Math.min(start + length, from) - start);
  const after = Math.max(0, start + length - Math.max(start, to + 1));
  return [start < from ? start : Math.max(from, start - (to - from + 1)), before + after];
}

/** Without the area's columns. A cell that reaches past them stays, narrower. The last column stays. */
export function removeColumns(grid: JsonObject, { left, right }: Area): JsonObject {
  const columns = columnsOf(grid).filter((_, x) => x < left || x > right);
  if (columns.length === 0) return grid;
  const places = placedCells(grid)
    .map((p) => {
      const [x, across] = cut(p.x, p.across, left, right);
      return { ...p, x, across };
    })
    .filter((p) => p.across > 0);
  return written(grid, columns, rowsOf(grid), places);
}

/** Without the area's rows, as {@link removeColumns}. */
export function removeRows(grid: JsonObject, { top, bottom }: Area): JsonObject {
  const rows = rowsOf(grid).filter((_, y) => y < top || y > bottom);
  if (rows.length === 0) return grid;
  const places = placedCells(grid)
    .map((p) => {
      const [y, down] = cut(p.y, p.down, top, bottom);
      return { ...p, y, down };
    })
    .filter((p) => p.down > 0);
  return written(grid, columnsOf(grid), rows, places);
}

const bordersOf = (cell: JsonObject): JsonObject => (isObject(cell.borders) ? cell.borders : {});

/** `cell` with `member` set, or removed when it is empty. */
function withMember(cell: JsonObject, member: string, value: Json | undefined): JsonObject {
  const { [member]: _old, ...rest } = cell;
  const empty = value === undefined || (isObject(value) && Object.keys(value).length === 0);
  return empty ? rest : { ...rest, [member]: value };
}

function withSide(cell: JsonObject, side: Side, border: Json | undefined): JsonObject {
  return withMember(cell, 'borders', withMember(bordersOf(cell), side, border));
}

/** The area's cells as one: every block in reading order, the first cell's look, the outer borders kept. */
export function mergeCells(grid: JsonObject, area: Area): JsonObject {
  const merged = cellsIn(grid, area);
  const first = merged[0];
  if (first === undefined || merged.length < 2) return grid;
  const corner = (x: number, y: number) =>
    merged.find((p) => p.x <= x && x < p.x + p.across && p.y <= y && y < p.y + p.down)?.cell ?? first.cell;
  let cell: JsonObject = { ...first.cell, blocks: merged.flatMap((p) => listOf(p.cell.blocks)) };
  cell = withSide(cell, 'right', bordersOf(corner(area.right, area.top)).right);
  cell = withSide(cell, 'bottom', bordersOf(corner(area.left, area.bottom)).bottom);
  const place = {
    x: area.left,
    y: area.top,
    across: area.right - area.left + 1,
    down: area.bottom - area.top + 1,
    cell,
  };
  const rest = placedCells(grid).filter((p) => !inside(p, area));
  return written(grid, columnsOf(grid), rowsOf(grid), [...rest, place]);
}

/** Each of the area's cells as cells of one place: the first keeps the blocks, all keep the look. */
export function splitCells(grid: JsonObject, area: Area): JsonObject {
  const places = placedCells(grid).flatMap((p): readonly Place[] => {
    if (!inside(p, area) || (p.across === 1 && p.down === 1)) return [p];
    return Array.from({ length: p.across * p.down }, (_, n) => {
      const [dx, dy] = [n % p.across, Math.floor(n / p.across)];
      let cell: JsonObject = n === 0 ? p.cell : { ...p.cell, blocks: [] };
      if (dy > 0) cell = withSide(cell, 'top', undefined);
      if (dy < p.down - 1) cell = withSide(cell, 'bottom', undefined);
      if (dx > 0) cell = withSide(cell, 'left', undefined);
      if (dx < p.across - 1) cell = withSide(cell, 'right', undefined);
      return { x: p.x + dx, y: p.y + dy, across: 1, down: 1, cell };
    });
  });
  return written(grid, columnsOf(grid), rowsOf(grid), places);
}

/** `member` set on every cell of the area. */
export function setCells(grid: JsonObject, area: Area, member: string, value: Json | undefined): JsonObject {
  const places = placedCells(grid).map((p) =>
    inside(p, area) ? { ...p, cell: withMember(p.cell, member, value) } : p,
  );
  return written(grid, columnsOf(grid), rowsOf(grid), places);
}

/** One side of `padding` set on every cell of the area. */
export function setPadding(grid: JsonObject, area: Area, side: Side, value: number | undefined): JsonObject {
  const places = placedCells(grid).map((p) => {
    if (!inside(p, area)) return p;
    const padding = isObject(p.cell.padding) ? p.cell.padding : {};
    return { ...p, cell: withMember(p.cell, 'padding', withMember(padding, side, value)) };
  });
  return written(grid, columnsOf(grid), rowsOf(grid), places);
}

/** What the area's cells share of `read`, or `undefined` when they differ. */
export function shared(grid: JsonObject, area: Area, read: (cell: JsonObject) => Json | undefined): Json | undefined {
  const values = cellsIn(grid, area).map((p) => read(p.cell));
  const first = values[0];
  return values.every((value) => JSON.stringify(value) === JSON.stringify(first)) ? first : undefined;
}

/**
 * The borders of the area by a preset. Of two cells that name one edge the later wins (R4), so a
 * neighbour's own line along an edge set here gives way, when that whole side lies along the area.
 */
export function setBorders(grid: JsonObject, area: Area, preset: BorderPreset, border: JsonObject): JsonObject {
  const outer = (p: Place, side: Side): boolean =>
    side === 'top'
      ? p.y === area.top
      : side === 'bottom'
        ? p.y + p.down - 1 === area.bottom
        : side === 'left'
          ? p.x === area.left
          : p.x + p.across - 1 === area.right;
  const wanted = (p: Place, side: Side): boolean =>
    preset === 'all' ||
    (preset === 'outside' && outer(p, side)) ||
    (preset === 'bottom' && side === 'bottom' && outer(p, side));
  const along = (p: Place, side: Side): boolean => {
    const across = p.x >= area.left && p.x + p.across - 1 <= area.right;
    const down = p.y >= area.top && p.y + p.down - 1 <= area.bottom;
    return side === 'top'
      ? across && p.y - 1 === area.bottom
      : side === 'bottom'
        ? across && p.y + p.down === area.top
        : side === 'left'
          ? down && p.x - 1 === area.right
          : down && p.x + p.across === area.left;
  };
  const places = placedCells(grid).map((p) => {
    let cell = p.cell;
    if (inside(p, area)) {
      for (const side of SIDES) {
        if (preset === 'none') cell = withSide(cell, side, undefined);
        else if (wanted(p, side)) cell = withSide(cell, side, border);
      }
    } else {
      for (const side of SIDES) {
        if (along(p, side) && (preset !== 'bottom' || OPPOSITE[side] === 'bottom')) {
          cell = withSide(cell, side, undefined);
        }
      }
    }
    return cell === p.cell ? p : { ...p, cell };
  });
  return written(grid, columnsOf(grid), rowsOf(grid), places);
}

/** The width of the area's columns. */
export function setWidth(grid: JsonObject, { left, right }: Area, width: JsonObject): JsonObject {
  return { ...grid, columns: columnsOf(grid).map((old, x) => (x >= left && x <= right ? width : old)) };
}

/** The height of the area's rows; `undefined` is as tall as the content. */
export function setHeight(grid: JsonObject, { top, bottom }: Area, height: JsonObject | undefined): JsonObject {
  return {
    ...grid,
    rows: rowsOf(grid).map((row, y) =>
      y >= top && y <= bottom && isObject(row) ? withMember(row, 'height', height) : row,
    ),
  };
}
